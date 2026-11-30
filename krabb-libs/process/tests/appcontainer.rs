//! Windows confinement, checked with real commands in each mode.

#![cfg(windows)]

use std::{
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    sync::Once,
};

use krabb_process::Confinement;

struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("krabb-ac-{name}-{}", std::process::id()));

        let _ = std::fs::remove_dir_all(&path);

        std::fs::create_dir_all(&path).unwrap();

        let real = path.canonicalize().unwrap();
        let text = real.to_string_lossy();

        Self(text.strip_prefix(r"\\?\").map_or(real.clone(), PathBuf::from))
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A sandbox for ROOTS that starts commands through the helper Cargo built for these tests.
fn confine(roots: &[PathBuf], hidden: &Path) -> Confinement {
    static HELPER: Once = Once::new();

    // SAFETY: set once, before any test reads the environment.
    HELPER.call_once(|| unsafe {
        std::env::set_var("KRABB_CONFINE_EXE", env!("CARGO_BIN_EXE_krabb-confine"));
    });

    Confinement::new(roots, &[hidden.to_path_buf()]).unwrap()
}

/// Whether `cmd /C SCRIPT` succeeds in CONFINEMENT, started in ROOT; what it printed shows in
/// the test's output, so a failure on a CI runner explains itself.
fn runs(confinement: &Confinement, root: &Path, script: &str) -> bool {
    let mut command = confinement.command("cmd.exe");

    let output = command.arg("/C").raw_arg(script).current_dir(root).output().unwrap();

    println!(
        "{script}: {}\nstdout: {}\nstderr: {}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );

    output.status.success()
}

#[test]
fn a_folder_command_reaches_only_its_folder_and_never_a_hidden_one() {
    let root = Folder::new("root");
    let outside = Folder::new("outside");
    let hidden = root.0.join("secret");

    std::fs::create_dir_all(&hidden).unwrap();
    std::fs::write(hidden.join("key"), "kept").unwrap();
    std::fs::write(outside.0.join("note"), "kept").unwrap();

    let confinement = confine(std::slice::from_ref(&root.0), &hidden);

    assert!(runs(&confinement, &root.0, "ver"));

    // What Windows holds for the hidden path and the confined token, for a failing runner.
    for path in [&hidden, &hidden.join("key"), &root.0] {
        let shown = std::process::Command::new("icacls").arg(path).output().unwrap();

        println!("{}", String::from_utf8_lossy(&shown.stdout));
    }

    runs(&confinement, &root.0, "whoami /groups");

    assert!(runs(&confinement, &root.0, "echo made> made.txt"));
    assert!(runs(&confinement, &root.0, "type made.txt"));

    assert!(!runs(
        &confinement,
        &root.0,
        &format!("type \"{}\"", outside.0.join("note").display())
    ));

    assert!(!runs(
        &confinement,
        &root.0,
        &format!("echo x> \"{}\"", outside.0.join("planted").display())
    ));

    assert!(!runs(&confinement, &root.0, &format!("type \"{}\"", hidden.join("key").display())));
    assert!(!outside.0.join("planted").exists());
}

#[test]
fn a_home_command_reads_widely_writes_its_folder_and_never_a_hidden_one() {
    let root = Folder::new("home-root");
    let home = Folder::new("home");
    let hidden = home.0.join("krabb");

    std::fs::create_dir_all(&hidden).unwrap();
    std::fs::write(hidden.join("credentials"), "kept").unwrap();
    std::fs::write(home.0.join("notes"), "public").unwrap();

    let roots = [root.0.clone(), home.0.clone()];
    let confinement = confine(&roots, &hidden);

    assert!(runs(&confinement, &root.0, "echo made> made.txt"));
    assert!(runs(&confinement, &root.0, &format!("type \"{}\"", home.0.join("notes").display())));

    assert!(!runs(
        &confinement,
        &root.0,
        &format!("echo x> \"{}\"", home.0.join("planted").display())
    ));

    assert!(!runs(
        &confinement,
        &root.0,
        &format!("type \"{}\"", hidden.join("credentials").display())
    ));

    assert!(!home.0.join("planted").exists());
}
