//! Downloads, verifies, and safely unpacks plugin release archives.

use crate::worktree::plain_path;
use crate::*;

pub(crate) fn archive(path: &Path) -> bool {
    path.file_name().is_some_and(|name| archive_name(&name.to_string_lossy().to_ascii_lowercase()))
}

pub(crate) fn archive_url(value: &str) -> bool {
    archive_name(value.split('?').next().unwrap_or(value))
}

fn archive_name(value: &str) -> bool {
    value.ends_with(".tar")
        || value.ends_with(".tar.gz")
        || value.ends_with(".tgz")
        || value.ends_with(".zip")
}

pub(crate) fn canonical_source(source: &str) -> String {
    let (base, fragment) =
        source.split_once('#').map_or((source, None), |(base, fragment)| (base, Some(fragment)));

    let path = base
        .strip_prefix("file://")
        .map(PathBuf::from)
        .or_else(|| Path::new(base).exists().then(|| PathBuf::from(base)))
        .or_else(|| relocated_plugin_source(Path::new(base)))
        .map(|path| relocated_plugin_source(&path).unwrap_or(path));

    let base = path.and_then(|path| std::fs::canonicalize(path).ok()).map_or_else(
        || base.to_owned(),
        |path| {
            if source.starts_with("file://") {
                format!("file://{}", path.display())
            } else {
                path.display().to_string()
            }
        },
    );

    fragment.map_or(base.clone(), |fragment| format!("{base}#{fragment}"))
}

pub(crate) fn embedded(value: &str) -> bool {
    let (scheme, rest) = if let Some(rest) = value.strip_prefix("https://") {
        ("https", rest)
    } else if let Some(rest) = value.strip_prefix("http://") {
        ("http", rest)
    } else if let Some(rest) = value.strip_prefix("ssh://") {
        ("ssh", rest)
    } else {
        return false;
    };

    let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);

    let Some((user, _)) = authority.split_once('@') else {
        return false;
    };

    scheme != "ssh" || user.contains(':')
}

pub(crate) fn archive_temp() -> Result<PathBuf, Box<dyn std::error::Error + Send + Sync>> {
    temp("krabb-archive")
}

pub(crate) fn temp(prefix: &str) -> Result<PathBuf, Box<dyn std::error::Error + Send + Sync>> {
    for _ in 0..8 {
        let mut bytes = [0_u8; 16];

        getrandom::fill(&mut bytes)?;

        let suffix = digest::hex(&bytes);
        let path = std::env::temp_dir().join(format!("{prefix}-{}-{suffix}", std::process::id()));

        match std::fs::create_dir(&path) {
            Ok(()) => {
                #[cfg(unix)]
                {
                    let mut permissions = std::fs::metadata(&path)?.permissions();
                    permissions.set_mode(0o700);
                    std::fs::set_permissions(&path, permissions)?;
                }

                return Ok(std::fs::canonicalize(path)?);
            }

            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error.into()),
        }
    }

    Err("Could not create a private temporary directory.".into())
}

pub(crate) fn verify_archive(
    path: &Path,
    expected: Option<&str>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    if std::fs::metadata(path)?.len() > ARCHIVE_LIMIT {
        return Err("Archive exceeds the size limit.".into());
    }

    let Some(expected) = expected else {
        return Err("Archive sources require a #sha256= checksum.".into());
    };

    let mut hash = Sha256::new();

    hash.update(std::fs::read(path)?);

    let actual = hex_digest(hash.finalize());

    if actual != expected.to_ascii_lowercase() {
        return Err("Archive checksum did not match the requested SHA-256.".into());
    }

    Ok(())
}

pub(crate) fn unpack(
    archive_path: &Path,
    destination: &Path,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    validate_archive(archive_path)?;
    archive_bounds(archive_path)?;

    let mut reader = Reader::new(archive_path, "x", "-q");

    if cfg!(windows) {
        reader.command.current_dir(plain_path(destination));
    } else {
        reader.command.arg(if reader.unzips { "-d" } else { "-C" }).arg(destination);
    }

    let output = reader.output()?;

    if !output.status.success() {
        return Err(
            format!("Archive extraction failed: {}", sentence(redact(&output.stderr))).into()
        );
    }

    safe_archive(destination)?;
    Ok(())
}

/// Refuses an archive that holds too much, before anything of it is written. The sizes in a listing
/// stand between dates in the language of the system, so this counts what really comes out.
pub(crate) fn archive_bounds(path: &Path) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let files = archive_names(path)?.lines().count();

    if files > ARCHIVE_FILES || Reader::new(path, "xO", "-p").exceeds(ARCHIVE_EXPANDED)? {
        return Err("Archive expands beyond its file or size limits.".into());
    }

    Ok(())
}

/// The system's program that reads an archive, with one of its options.
struct Reader<'a> {
    command: std::process::Command,
    path: &'a Path,
    unzips: bool,
}

impl<'a> Reader<'a> {
    /// Reads PATH with the options TAR of `tar`, or UNZIP of `unzip`. The `tar` of Windows reads zip files, too.
    ///
    /// On Windows it gets the archive as its input and never sees a path, because arguments cannot hold
    /// each letter that the name of a folder can have there.
    fn new(path: &'a Path, tar: &str, unzip: &str) -> Self {
        let name = path.to_string_lossy().to_ascii_lowercase();
        let unzips = name.ends_with(".zip") && !cfg!(windows);
        let mut command = std::process::Command::new(if unzips { "unzip" } else { "tar" });

        if unzips {
            command.args(unzip.split(' '));
        } else {
            let zipped = name.ends_with(".tar.gz") || name.ends_with(".tgz");

            command.arg(format!("-{tar}{}f", if zipped { "z" } else { "" }));
        }

        command.arg(if cfg!(windows) { Path::new("-") } else { path });

        Self { command, path, unzips }
    }

    fn input(&self) -> std::io::Result<Stdio> {
        if cfg!(windows) { Ok(std::fs::File::open(self.path)?.into()) } else { Ok(Stdio::null()) }
    }

    fn output(mut self) -> std::io::Result<std::process::Output> {
        let input = self.input()?;

        command_output_from(&mut self.command, input, None, u64::MAX)
    }

    fn listing(self) -> Result<String, Box<dyn std::error::Error + Send + Sync>> {
        let output = self.output()?;

        if !output.status.success() {
            return Err("Archive listing failed.".into());
        }

        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }

    /// Whether it prints more than LIMIT bytes. It is stopped there, so it cannot go on forever.
    fn exceeds(mut self, limit: u64) -> Result<bool, Box<dyn std::error::Error + Send + Sync>> {
        let input = self.input()?;

        let mut child =
            self.command.stdin(input).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;

        let output = child.stdout.take().ok_or("Process has no stdout.")?;
        let (sender, counted) = std::sync::mpsc::channel();

        thread::spawn(move || {
            let _ = sender.send(std::io::copy(&mut output.take(limit + 1), &mut std::io::sink()));
        });

        let counted = counted.recv_timeout(COMMAND_TIME);

        if !matches!(counted, Ok(Ok(bytes)) if bytes <= limit) {
            let _ = child.kill();
        }

        let status = child.wait()?;
        let bytes = counted.map_err(|_| "Archive could not be read within the time limit.")??;

        if bytes <= limit && !status.success() {
            return Err("Archive content could not be read.".into());
        }

        Ok(bytes > limit)
    }
}

/// The path of each entry, one in each line.
fn archive_names(path: &Path) -> Result<String, Box<dyn std::error::Error + Send + Sync>> {
    Reader::new(path, "t", "-Z1").listing()
}

pub(crate) fn validate_archive(
    path: &Path,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    for value in archive_names(path)?.lines() {
        let path = std::path::Path::new(value.trim());

        if path.is_absolute()
            || path.components().any(|part| part == std::path::Component::ParentDir)
        {
            return Err("Archive contains an unsafe path.".into());
        }
    }

    validate_archive_types(path)
}

fn validate_archive_types(path: &Path) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let reader = Reader::new(path, "tv", "-Z -v");
    let unzips = reader.unzips;

    for line in reader.listing()?.lines() {
        let kind = if unzips {
            line.strip_prefix("  Unix file attributes (")
                .and_then(|value| value.split_once("): "))
                .and_then(|(_, value)| value.trim_start().as_bytes().first().copied())
        } else {
            line.as_bytes().first().copied()
        };

        if kind.is_some_and(|kind| !matches!(kind, b'-' | b'd')) {
            return Err("Archive contains a link or special file, which is not allowed.".into());
        }
    }

    Ok(())
}

pub(crate) fn safe_archive(root: &Path) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let root = std::fs::canonicalize(root)?;
    let mut files = 0_usize;
    let mut bytes = 0_u64;

    safe_archive_at(&root, &mut files, &mut bytes)
}

pub(crate) fn safe_archive_at(
    root: &Path,
    files: &mut usize,
    bytes: &mut u64,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    for entry in std::fs::read_dir(root)? {
        let entry = entry?;
        let path = entry.path();
        let kind = entry.file_type()?;

        if kind.is_symlink() {
            return Err("Archive contains a symbolic link, which is not allowed.".into());
        }

        #[cfg(unix)]
        if kind.is_file() && std::os::unix::fs::MetadataExt::nlink(&std::fs::metadata(&path)?) > 1 {
            return Err("Archive contains a hard link, which is not allowed.".into());
        }

        if !std::fs::canonicalize(&path)?.starts_with(root) {
            return Err("Archive contains a path outside its extraction root.".into());
        }

        if kind.is_dir() {
            safe_archive_at(&path, files, bytes)?;
        } else if kind.is_file() {
            *files = files.saturating_add(1);
            *bytes = bytes.saturating_add(std::fs::metadata(&path)?.len());

            if *files > ARCHIVE_FILES || *bytes > ARCHIVE_EXPANDED {
                return Err("Archive expands beyond its file or size limits.".into());
            }
        }
    }

    Ok(())
}

pub(crate) fn archive_root(
    temp: &Path,
) -> Result<PathBuf, Box<dyn std::error::Error + Send + Sync>> {
    if temp.join("krabb-plugin.toml").is_file() {
        return Ok(temp.to_path_buf());
    }

    let roots = std::fs::read_dir(temp)?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.is_dir() && path.join("krabb-plugin.toml").is_file())
        .collect::<Vec<_>>();

    if roots.len() == 1 {
        Ok(roots[0].clone())
    } else {
        Err("Archive must contain one plugin root with krabb-plugin.toml.".into())
    }
}

pub(crate) fn download(
    url: &str,
    destination: &Path,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    download_with(url, destination, None, ARCHIVE_LIMIT)
}

/// Downloads a small document such as an index or checksum list, refusing one over `limit`.
pub(crate) fn download_bounded(
    url: &str,
    limit: u64,
) -> Result<Vec<u8>, Box<dyn std::error::Error + Send + Sync>> {
    let temp = temp("krabb-download")?;
    let path = temp.join("document");

    let result =
        download_with(url, &path, None, limit).and_then(|()| Ok(read_bounded(&path, limit)?));

    let _ = std::fs::remove_dir_all(&temp);

    result
}

/// Downloads at most `limit` bytes from `url`, sending the request headers stored in
/// `headers` to its origin only.
pub(crate) fn download_with(
    url: &str,
    destination: &Path,
    headers: Option<&Path>,
    limit: u64,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let connect = DOWNLOAD_CONNECT.to_string();
    let time = DOWNLOAD_TIME.to_string();
    let name = destination.file_name().ok_or("The download has no file name.")?;
    let folder = destination.parent().ok_or("The download has no folder.")?;

    // The arguments of a Windows program cannot hold each letter that a path can have there.
    let mut command = std::process::Command::new("curl");

    command.current_dir(plain_path(folder));

    let input = match headers {
        Some(headers) => {
            command.args(["--header", "@-"]);
            std::fs::File::open(headers)?.into()
        }

        None => Stdio::null(),
    };

    let output = match command_output_from(
        command
            .args([
                "--fail",
                "--silent",
                "--show-error",
                "--location",
                "--proto",
                "=https",
                "--tlsv1.2",
                "--connect-timeout",
                &connect,
                "--max-time",
                &time,
                "--max-filesize",
                &limit.to_string(),
                "--output",
            ])
            .arg(name)
            .arg(url),
        input,
        // Only this archive counts: an update stages every archive in one directory, and their
        // sum can pass one archive's limit, as Windows builds do.
        Some(destination),
        limit,
    ) {
        Ok(output) => output,

        Err(error) => {
            let _ = std::fs::remove_file(destination);
            return Err(error.into());
        }
    };

    if !output.status.success() {
        return Err(format!("Download failed: {}", sentence(redact(&output.stderr))).into());
    }

    if std::fs::metadata(destination)?.len() > limit {
        let _ = std::fs::remove_file(destination);

        return Err("Download exceeded the size limit.".into());
    }

    Ok(())
}
