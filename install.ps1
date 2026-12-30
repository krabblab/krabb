$ErrorActionPreference = "Stop"

function Show-Usage {
    Write-Output "Usage: install.ps1 [PLUGIN[@VERSION]]"
    Write-Output "Install Krabb core from a release, or one official plugin from the plugin index."
    Write-Output "Environment: KRABB_CHANNEL (stable, unstable, main, or next),"
    Write-Output "KRABB_VERSION, KRABB_REF (a commit, for main or next), KRABB_REPOSITORY"
    Write-Output "(a fork or mirror for main or next to build from), KRABB_RELEASE_BASE"
    Write-Output "(core), KRABB_PREFIX (such as C:\Program Files\Krabb for"
    Write-Output "a system service), KRABB_BIN, and KRABB_KEEP_PATH=1 to leave the user PATH unchanged."
}

function Stop-Install([string] $Message) {
    [Console]::Error.WriteLine("[ERROR] $Message")

    # Under `irm | iex` the script runs in the user's own session, where exit would close it.
    if ($PSCommandPath) { exit 2 }
    throw "Krabb was not installed."
}

function Write-Install([string] $Message) {
    Write-Output "[INFO] $Message"
}

# Where Krabb's programs go: the person's own folder, or KRABB_PREFIX, such as a folder only
# administrators can change for a system service.
$bin = if ($env:KRABB_PREFIX) {
    Join-Path $env:KRABB_PREFIX "bin"
} else {
    Join-Path $env:LOCALAPPDATA "Krabb/bin"
}

if ($args.Count -eq 1 -and ($args[0] -eq "--help" -or $args[0] -eq "-h")) {
    Show-Usage
    exit 0
}
if ($args.Count -gt 1) {
    Show-Usage
    exit 2
}

$plugin = if ($args.Count -eq 1) { $args[0] } else { "core" }
if ($plugin -cnotmatch '^[a-z0-9][a-z0-9-]*(@[0-9A-Za-z.-]+)?\z') { Stop-Install "Plugin ID '$plugin' is not valid." }

if ($plugin -like "core@*") { Stop-Install "Set KRABB_VERSION to choose a Krabb version." }

if ($plugin -ne "core") {
    $id = $plugin.Split("@")[0]
    if ($env:KRABB_VERSION) {
        Stop-Install "KRABB_VERSION applies to Krabb itself; install a plugin version with $id@VERSION."
    }
    if ($env:KRABB_RELEASE_BASE) {
        Stop-Install "KRABB_RELEASE_BASE applies to Krabb itself; plugins come from the plugin index."
    }
    $krabb = if ($env:KRABB_BIN) {
        $env:KRABB_BIN
    } else {
        Join-Path $bin "krabb.exe"
    }
    if (-not (Test-Path -LiteralPath $krabb -PathType Leaf)) {
        $command = Get-Command krabb.exe -ErrorAction SilentlyContinue
        if ($command) { $krabb = $command.Source }
    }
    if (-not (Test-Path -LiteralPath $krabb -PathType Leaf)) {
        Stop-Install "Install the Krabb core before installing an official plugin."
    }
    & $krabb plugin install $plugin --yes
    if ($LASTEXITCODE -ne 0) { Stop-Install "The Krabb plugin installation failed." }
    Write-Install "Installed plugin $plugin."
    exit 0
}

$repository = "https://github.com/krabblab/krabb"
if ($env:KRABB_REPOSITORY) { $repository = $env:KRABB_REPOSITORY }
$uninstaller = "https://krabb.sh/uninstall.ps1"

# A pinned release candidate implies the unstable channel unless one is named; the release path
# settles that once it knows the version.
$channel = if ($env:KRABB_CHANNEL) { $env:KRABB_CHANNEL } else { "stable" }

# Main builds main, the current release line, and next builds the coming release. Main was
# called mainline until 0.2, so that name still installs it.
$branches = @{ "main" = "main"; "next" = "next" }

if ($channel -ceq "mainline") {
    Write-Install "The mainline channel is now called main, so KRABB_CHANNEL=main installs it."
    $channel = "main"
}
if ($channel -ceq "edge") {
    Stop-Install ("The edge channel is now main and next, which build those branches; set " +
        "KRABB_CHANNEL to one of them.")
}
if ($channel -cnotin @("stable", "unstable", "main", "next")) {
    Stop-Install ("KRABB_CHANNEL '$channel' is not a channel; use stable, unstable, main, " +
        "or next.")
}

$branch = $branches[$channel]

if (-not $branch -and $env:KRABB_REF) {
    Stop-Install ("KRABB_REF chooses the commit main or next builds; set KRABB_CHANNEL " +
        "to one of them.")
}
if (-not $branch -and $env:KRABB_REPOSITORY) {
    Stop-Install ("KRABB_REPOSITORY is the repository main or next builds from; set " +
        "KRABB_CHANNEL to one of them.")
}
# The same addresses Krabb accepts when it records the repository, checked before a long build.
# Git would read one that starts with a dash as an option, and a password in the address would
# be saved, printed, and logged.
if ($repository -cmatch '^(https://[^/]*@|ssh://[^/]*:[^/]*@)') {
    Stop-Install "KRABB_REPOSITORY must not hold credentials; give Git a credential helper instead."
}

$scp = $repository -cmatch '^[^:/]*@[^:/]*:.'
$rooted = $repository -cmatch '^([A-Za-z]:[\\/]|\\\\)'

if ($repository.StartsWith("-") -or $repository -match '\p{Cc}' -or
    -not ($repository -cmatch '^(https|ssh|file)://.' -or $scp -or $rooted)) {
    Stop-Install "KRABB_REPOSITORY '$repository' is not a repository address."
}
if ($branch -and $env:KRABB_VERSION) {
    Stop-Install "$channel builds from source, so leave KRABB_VERSION unset."
}

# An installed Krabb changes only through `krabb update`, which keeps a recovery point and
# restarts what runs; installing over it would skip both. Another version or channel takes an
# uninstall first.
if (Test-Path -LiteralPath (Join-Path $bin "krabb.exe") -PathType Leaf) {
    Stop-Install ("Krabb is already installed in $bin.`nUpdate it with ``krabb update``.`n" +
        "For a clean install, such as another version or channel, uninstall it first with " +
        "``irm $uninstaller | iex``, which keeps your home, then run this installer again.")
}

# Puts krabb.exe, krabb-daemon.exe, and the logon task's krabb-launcher.exe into place from the
# files at KRABB, DAEMON, and LAUNCHER. Releases before the launcher have none.
function Install-Binaries([string] $Krabb, [string] $Daemon, [string] $Launcher) {
    New-Item -ItemType Directory -Force -Path $bin | Out-Null

    $sources = [ordered]@{ "krabb.exe" = $Krabb; "krabb-daemon.exe" = $Daemon }
    if ($Launcher -and (Test-Path -LiteralPath $Launcher)) { $sources["krabb-launcher.exe"] = $Launcher }

    foreach ($name in $sources.Keys) {
        $temporary = Join-Path $bin ".$name.tmp"
        Copy-Item $sources[$name] $temporary
        Move-Item -Force $temporary (Join-Path $bin $name)
    }

    Write-Install "Installed Krabb in $bin."
}

# Puts the bin folder on the user PATH and says how to set Krabb up.
function Complete-Install {
    # Read and write the raw value, so entries such as %USERPROFILE%\bin stay unexpanded.
    $environment = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey("Environment")
    try {
        $path = [string]$environment.GetValue("Path", "", "DoNotExpandEnvironmentNames")
        if (-not $env:KRABB_KEEP_PATH -and ($path -split ";") -notcontains $bin) {
            $entries = @($path, $bin) | Where-Object { $_ }
            $environment.SetValue("Path", ($entries -join ";"), "ExpandString")

            # A registry write alone does not tell Windows to refresh new terminals' environment;
            # changing a variable through .NET broadcasts that notice.
            [Environment]::SetEnvironmentVariable("KRABB_PATH_REFRESH", "1", "User")
            [Environment]::SetEnvironmentVariable("KRABB_PATH_REFRESH", $null, "User")
            Write-Output ""
            Write-Install "Added $bin to your user PATH for new terminals."
        }
    } finally {
        $environment.Close()
    }

    if (($env:Path -split ";") -notcontains $bin) { $env:Path = "$env:Path;$bin" }
    Write-Output ""
    Write-Install "Set up Krabb with ``krabb init``."
}

# Builds Krabb from the channel's branch in a clone under TMP, which Krabb keeps for its updates.
function Install-FromSource([string] $Tmp) {
    foreach ($program in @("git", "cargo")) {
        if (-not (Get-Command $program -ErrorAction SilentlyContinue)) {
            Stop-Install ("$channel builds Krabb on this machine, which needs $program; " +
                "install Git and Rust (https://rustup.rs), then try again.")
        }
    }

    # The branch's newest commit, or the one KRABB_REF names on it.
    $commit = if ($env:KRABB_REF) { $env:KRABB_REF } else { "" }

    if ($commit -and $commit -cnotmatch '^[0-9a-f]{7,40}\z') {
        Stop-Install "'$commit' is not a commit; use 7 to 40 of its hexadecimal digits."
    }

    $source = Join-Path $Tmp "source"

    Write-Install "Cloning $branch from $repository."
    & git clone --quiet --filter=blob:none --no-checkout --branch $branch $repository $source
    if ($LASTEXITCODE -ne 0) {
        Stop-Install "Cannot clone $branch from $repository; check the branch and the connection."
    }

    $revision = if ($commit) { $commit } else { "HEAD" }

    & git -C $source merge-base --is-ancestor $revision HEAD 2>$null
    if ($LASTEXITCODE -ne 0) { Stop-Install "Commit $commit is not on $branch." }

    & git -C $source checkout --quiet --detach $revision
    if ($LASTEXITCODE -ne 0) { Stop-Install "Cannot check out $revision of $branch." }

    $full = (& git -C $source rev-parse HEAD).Trim()
    $short = (& git -C $source rev-parse --short=7 HEAD).Trim()
    $built = Join-Path $source "target"

    Write-Install "Building Krabb from $branch at $short; the first build takes a while."
    $env:KRABB_COMMIT = $full
    $env:CARGO_TARGET_DIR = $built
    try {
        Push-Location $source
        & cargo build --release --locked -p krabb -p krabb-daemon
        $status = $LASTEXITCODE
    } finally {
        Pop-Location
        Remove-Item Env:KRABB_COMMIT, Env:CARGO_TARGET_DIR -ErrorAction SilentlyContinue
    }
    if ($status -ne 0) { Stop-Install "Cargo could not build Krabb from $branch at $short." }

    $release = Join-Path $built "release"
    Install-Binaries (Join-Path $release "krabb.exe") (Join-Path $release "krabb-daemon.exe") `
        (Join-Path $release "krabb-launcher.exe")

    $krabb = Join-Path $bin "krabb.exe"
    $preference = $ErrorActionPreference

    # Windows PowerShell stops on a native command's stderr under Stop, so the answer is read
    # whole instead and judged by its exit code.
    $ErrorActionPreference = "Continue"
    try {
        # Each line is taken as text, so Windows PowerShell adds no error record around it.
        $answer = (& $krabb update --adopt $channel --source $source 2>&1 |
            ForEach-Object { "$_" }) -join "`n"
        $status = $LASTEXITCODE

        # Main was called mainline until 0.2, so a commit from before then answers that main is
        # not a channel and knows only mainline. Any other failure is the answer to show.
        if ($status -ne 0 -and $channel -ceq "main" -and
            $answer -cmatch "[Mm]ain is not a channel Krabb can follow") {
            $answer = (& $krabb update --adopt mainline --source $source 2>&1 |
                ForEach-Object { "$_" }) -join "`n"
            $status = $LASTEXITCODE
        }

        # A commit from before the main and next channels rejects their names as a usage error,
        # exit 2, and knows them as the edge channel on their branch; any other answer is shown.
        if ($status -eq 2) {
            & $krabb update --adopt edge --branch $branch --source $source
            $status = $LASTEXITCODE
        } elseif ($answer.Trim()) {
            Write-Host $answer.Trim()
        }
    } finally {
        $ErrorActionPreference = $preference
    }
    $adopted = $status -eq 0

    # Without its record the build would follow a published channel, so it does not stay.
    if (-not $adopted) {
        $built = "krabb.exe", "krabb-daemon.exe", "krabb-launcher.exe" |
            ForEach-Object { Join-Path $bin $_ }
        Remove-Item -Force -ErrorAction SilentlyContinue $built
        Stop-Install ("Krabb could not keep the clone it was built from, so it was removed " +
            "again; try again.")
    }

    Complete-Install
}

# The machine's architecture as a release target names it, or $null for one Krabb has no
# build for. A name may be .NET's (X64, Arm64) or Windows' (AMD64, ARM64).
function Get-Target([string] $Name) {
    switch ($Name) {
        { $_ -in "X64", "AMD64" } { return "x86_64" }
        "Arm64" { return "aarch64" }
        default { return $null }
    }
}

# Windows PowerShell's .NET Framework may lack RuntimeInformation or answer for the process
# instead of the machine, so Windows' own variables decide when it gives no usable answer.
# PROCESSOR_ARCHITEW6432 names the machine when a 32-bit PowerShell runs on 64-bit Windows.
function Get-Architecture {
    $reported = $null

    try {
        $reported = "$([System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture)"
    } catch {
        $reported = $null
    }

    $windows = if ($env:PROCESSOR_ARCHITEW6432) {
        $env:PROCESSOR_ARCHITEW6432
    } else {
        $env:PROCESSOR_ARCHITECTURE
    }

    # An x64 PowerShell emulated on ARM64 Windows hears X64 from .NET, while Windows still
    # names ARM64, so a native ARM64 build is chosen whenever Windows says so.
    if ((Get-Target $windows) -eq "aarch64") { return "aarch64" }

    foreach ($name in @($reported, $windows)) {
        $target = Get-Target $name

        if ($target) { return $target }
    }

    $seen = @($reported, $windows) | Where-Object { $_ } | Select-Object -Unique

    if (-not $seen) { $seen = @("unknown") }

    Stop-Install ("Krabb has no build for this machine's architecture ($($seen -join ', ')). " +
        "It runs on x64 and ARM64 Windows.")
}

# Smart App Control runs only signed or well-known programs, so it blocks Krabb's unsigned
# builds at their first run. Stopping here keeps a half-working install off the machine. Its
# state is 1 when it enforces, 0 when it is off, and 2 while it only evaluates.
function Test-SmartAppControl {
    try {
        $policy = Get-ItemProperty -Path "HKLM:\SYSTEM\CurrentControlSet\Control\CI\Policy" `
            -Name VerifiedAndReputablePolicyState -ErrorAction Stop
    } catch {
        return
    }

    if ($policy.VerifiedAndReputablePolicyState -eq 1) {
        Stop-Install ("Smart App Control is on, and it blocks Krabb's unsigned Windows build. " +
            "Use Krabb in WSL with install.sh, or on a PC where Smart App Control is off " +
            "(Windows Security, App & browser control).")
    }
}

$arch = Get-Architecture

Test-SmartAppControl

# What a branch builds is no release, so none of what follows is about it.
if ($branch) {
    $tmp = Join-Path ([IO.Path]::GetTempPath()) ([IO.Path]::GetRandomFileName())
    New-Item -ItemType Directory -Path $tmp | Out-Null

    try {
        Install-FromSource $tmp
    } finally {
        if (Test-Path -LiteralPath $tmp) { Remove-Item -Recurse -Force $tmp }
    }

    return
}

$pattern = '^[0-9]+\.[0-9]+\.[0-9]+([.-][0-9A-Za-z.-]+)?$'
$releases = "https://github.com/krabblab/krabb/releases"
$script = "https://krabb.sh/install.ps1"
$target = "$arch-pc-windows-msvc"
$invalid = "is not valid. Use a version such as 0.1.0 or 0.1.0-rc.1."

# A copy attached to a release names that release here, so it installs the release it came from.
$stamp = ""

# The releases that krabb.sh checked for the signed proof that our release workflow built them, the
# newest first, each with the checksum of its SHA256SUMS. The site fills this in when it is built.
$checked = ""
$releasesChecked = [ordered]@{}

foreach ($line in $checked -split "`n") {
    $words = @($line.Trim() -split " ")
    if ($words.Count -eq 2) { $releasesChecked[$words[0]] = $words[1] }
}

$requested = if ($env:KRABB_VERSION) { $env:KRABB_VERSION } else { $stamp }

# The newest checked release that the channel follows.
if (-not $requested -and -not $env:KRABB_RELEASE_BASE) {
    $requested = $releasesChecked.Keys |
        Where-Object { $channel -eq "unstable" -or -not $_.Contains("-") } |
        Select-Object -First 1

    if (-not $requested) {
        Stop-Install ("This copy of the installer knows no checked $channel release.`n" +
            "Get the one from krabb.sh with ``irm $script | iex``.")
    }
}

if ($stamp -and $env:KRABB_VERSION -and ($env:KRABB_VERSION -replace '^v', '') -ne $stamp) {
    $other = $env:KRABB_VERSION -replace '^v', ''

    Stop-Install ("This installer came with Krabb $stamp and installs no other version.`n" +
        "Get $other with ``$env:KRABB_VERSION='$other'; irm $script | iex``.")
}

if ($requested) {
    $version = $requested -replace '^v', ''
    if ($version -notmatch $pattern) { Stop-Install "Version '$version' $invalid" }
    $base = "$releases/download/v$version"
    $missing = "Cannot reach Krabb $version; check the version and the connection."
} else {
    $version = $null
}
if ($env:KRABB_RELEASE_BASE) {
    $base = $env:KRABB_RELEASE_BASE
    $missing = "Cannot download SHA256SUMS from $base."
}
$base = $base.TrimEnd('/')
if ($base -notmatch '^(https://|file://)') {
    Stop-Install "KRABB_RELEASE_BASE must use https:// or file://."
}

function Get-Release([string]$Uri, [string]$Path) {
    if ($Uri.StartsWith("file://")) {
        Copy-Item ([Uri]$Uri).LocalPath $Path
    } else {
        Invoke-WebRequest -UseBasicParsing -TimeoutSec 120 $Uri -OutFile $Path
    }
}

$name = "krabb"
$tmp = Join-Path ([IO.Path]::GetTempPath()) ([IO.Path]::GetRandomFileName())
New-Item -ItemType Directory -Path $tmp | Out-Null
try {
    $checksumsPath = Join-Path $tmp "SHA256SUMS"
    try { Get-Release "$base/SHA256SUMS" $checksumsPath } catch {
        Stop-Install $missing
    }
    $checksums = @{}
    foreach ($entry in Get-Content $checksumsPath) {
        $parts = $entry -split '\s+', 3
        if ($parts.Count -ge 2) {
            $checksums[$parts[1].TrimStart('*')] = $parts[0].ToLowerInvariant()
        }
    }

    if (-not $version) {
        $suffix = "-$target.zip"
        # Krabb's archive is krabb-v…, or krabb-core-v… in releases before 0.2.
        $latest = $checksums.Keys |
            Where-Object {
                ($_.StartsWith("krabb-v") -or $_.StartsWith("krabb-core-v")) -and $_.EndsWith($suffix)
            } |
            Select-Object -First 1
        if (-not $latest) { Stop-Install "The latest Krabb release has no build for $target." }
        $version = $latest -replace '^krabb-(core-)?v', '' -replace "$([regex]::Escape($suffix))$", ''
        if ($version -notmatch $pattern) { Stop-Install "Version '$version' $invalid" }
    }

    # A file and its checksum from the same place say nothing about who built it, so the list has to
    # know the release. A copy attached to a release is one of its files, and only installs that one.
    # KRABB_UNVERIFIED is for our own tests, and never for a download.
    $isTest = $base.StartsWith("file://") -and $env:KRABB_UNVERIFIED -eq "1"

    if ($version -ne $stamp -and -not $isTest) {
        $wanted = $releasesChecked[$version]

        if (-not $wanted) {
            Stop-Install ("Krabb $version is not among the releases this installer has checked.`n" +
                "If it just came out, try again in an hour with " +
                "```$env:KRABB_VERSION='$version'; irm $script | iex``.")
        }

        $sums = (Get-FileHash $checksumsPath -Algorithm SHA256).Hash.ToLowerInvariant()

        if ($sums -ne $wanted) {
            Stop-Install ("Krabb $version at $base is not the one that was checked.`n" +
                "Do not use its files, and report it at https://github.com/krabblab/krabb/issues.")
        }
    }

    # Releases before 0.2 publish Krabb's archive only under its old name.
    $archive = "krabb-v$version-$target.zip"
    if (-not $checksums.ContainsKey($archive)) { $archive = "krabb-core-v$version-$target.zip" }
    $archivePath = Join-Path $tmp $archive
    Write-Install "Downloading $archive."
    try {
        Get-Release "$base/$archive" $archivePath
    } catch {
        Stop-Install "Cannot download $archive."
    }

    $expected = $checksums[$archive]
    if (-not $expected) { Stop-Install "Checksum is missing for '$archive'." }
    $actual = (Get-FileHash $archivePath -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($actual -ne $expected) { Stop-Install "Checksum verification failed for '$archive'." }

    Expand-Archive $archivePath -DestinationPath $tmp
    $file = Get-ChildItem $tmp -Recurse -File -Filter "$name.exe" | Select-Object -First 1
    if (-not $file) { Stop-Install "The archive does not contain '$name.exe'." }
    $daemon = Get-ChildItem $tmp -Recurse -File -Filter "krabb-daemon.exe" | Select-Object -First 1
    if (-not $daemon) { Stop-Install "The archive does not contain 'krabb-daemon.exe'." }
    $launcher = Get-ChildItem $tmp -Recurse -File -Filter "krabb-launcher.exe" | Select-Object -First 1

    if ($version.Contains("-")) {
        if (-not $env:KRABB_CHANNEL) { $channel = "unstable" }
        if ($channel -ne "unstable") {
            Stop-Install "Krabb $version is a release candidate; set KRABB_CHANNEL=unstable for it."
        }
    }

    Install-Binaries $file.FullName $daemon.FullName $(if ($launcher) { $launcher.FullName })

    # A record left by a newer release would outlast one that cannot write its own.
    Remove-Item -Force -ErrorAction SilentlyContinue (Join-Path $bin ".krabb-channel.json")

    # Releases from before channels were recorded do not know --adopt and follow the channel
    # their version implies; any other failure says what went wrong.
    try {
        $answer = & (Join-Path $bin "krabb.exe") update --adopt $channel 2>&1 | Out-String
        $adopted = $LASTEXITCODE -eq 0
    } catch {
        $answer = "$_"
        $adopted = $false
    }
    if (-not $adopted -and $answer -match '--adopt') {
        Write-Install "Krabb $version follows the channel its version implies."
    } elseif (-not $adopted) {
        Write-Install ("Krabb could not record the $channel channel, so it follows the one its " +
            "version implies: $($answer.Trim())")
    }

    Complete-Install
} finally {
    if (Test-Path -LiteralPath $tmp) { Remove-Item -Recurse -Force $tmp }
}
