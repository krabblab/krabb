param([switch] $Purge, [switch] $Yes, [switch] $Help)

$ErrorActionPreference = "Stop"

function Show-Usage {
    Write-Output "Usage: uninstall.ps1 [-Purge] [-Yes]"
    Write-Output "Remove Krabb software: its service and the krabb and krabb-daemon binaries."
    Write-Output "KRABB_HOME stays with plugins, settings, credentials, and conversations."
    Write-Output "-Purge  Also remove KRABB_HOME, its credential entry, and the stores Krabb created."
    Write-Output "-Yes    Skip the confirmation that -Purge asks for."
    Write-Output "Environment: KRABB_PREFIX, KRABB_HOME when no service is installed, and"
    Write-Output "KRABB_KEEP_PATH=1."
}

function Stop-Uninstall([string] $Message) {
    [Console]::Error.WriteLine("[ERROR] $Message")

    # Under `irm | iex` the script runs in the user's own session, where exit would close it.
    if ($PSCommandPath) { exit 2 }
    throw "Krabb was not uninstalled."
}

function Write-Uninstall([string] $Message) {
    Write-Output "[INFO] $Message"
}

# Starts a group of output lines, with one blank line before it once anything was printed.
$script:spaced = $false
function Start-Section {
    if ($script:spaced) { Write-Output "" }
    $script:spaced = $true
}

# Native tools report failures through exit codes; a missing or broken one must not stop the
# uninstall, so each call is isolated and only its exit code counts.
function Invoke-Tool([string] $Program, [string[]] $Arguments) {
    $previous = $ErrorActionPreference
    $ErrorActionPreference = "Continue"

    try {
        $output = & $Program @Arguments 2>&1
        return [pscustomobject]@{ Ok = ($LASTEXITCODE -eq 0); Output = ($output | Out-String) }
    } catch {
        return [pscustomobject]@{ Ok = $false; Output = "" }
    } finally {
        $ErrorActionPreference = $previous
    }
}

if ($Help) {
    Show-Usage
    return
}

$profileRoot = if ($env:HOME) { $env:HOME } else { $env:USERPROFILE }
if (-not $profileRoot -or -not $env:LOCALAPPDATA) { Stop-Uninstall "USERPROFILE and LOCALAPPDATA must be set." }

$bin = if ($env:KRABB_PREFIX) {
    Join-Path $env:KRABB_PREFIX "bin"
} else {
    Join-Path $env:LOCALAPPDATA "Krabb\bin"
}
$krabb = Join-Path $bin "krabb.exe"
$daemon = Join-Path $bin "krabb-daemon.exe"
$definition = Join-Path $profileRoot "krabb-service.xml"
$label = "it.airscript.krabb"
$removed = [Collections.Generic.List[string]]::new()
$kept = [Collections.Generic.List[string]]::new()

# Only a service that runs this installation's daemon belongs to this installation; the Krabb
# service is machine-wide, so another user's or another build's service stays.
$service = Get-Service -Name Krabb -ErrorAction SilentlyContinue
$owned = $false
$environment = @{}

if ($service) {
    $query = Invoke-Tool "sc.exe" @("qc", "Krabb")
    $runs = if ($query.Output -match 'BINARY_PATH_NAME\s*:\s*"([^"]+)"') { $Matches[1] } else { "" }

    if ($runs -and [string]::Equals($runs, $daemon, [StringComparison]::OrdinalIgnoreCase)) {
        $owned = $true
        $key = "HKLM:\SYSTEM\CurrentControlSet\Services\Krabb"
        $values = (Get-ItemProperty -Path $key -Name Environment -ErrorAction SilentlyContinue).Environment

        foreach ($entry in @($values)) {
            if ($entry -match '^(KRABB_[A-Z_]+)=(.*)$') { $environment[$Matches[1]] = $Matches[2] }
        }
    } else {
        $kept.Add("the Krabb service, which runs $(if ($runs) { $runs } else { 'another installation' })")
    }
}

# Without an administrator the background service is a logon task, whose daemon starts itself
# again when it ends, so only a task that runs this installation's daemon is this installation's.
$task = Get-ScheduledTask -TaskName Krabb -ErrorAction SilentlyContinue
$taskRuns = if ($task) {
    (@($task.Actions) | ForEach-Object { "$($_.Execute) $($_.Arguments)" }) -join " "
} else {
    ""
}
$ownedTask = [bool]$task -and $taskRuns.IndexOf($daemon, [StringComparison]::OrdinalIgnoreCase) -ge 0

if ($task -and -not $ownedTask) { $kept.Add("the Krabb logon task, which runs another installation") }

# The installed service names the home and stores this installation really uses.
function Get-KrabbPath([string] $Name) {
    if ($environment.ContainsKey($Name)) { return $environment[$Name] }
    return [Environment]::GetEnvironmentVariable($Name)
}

$configRoot = if ($env:XDG_CONFIG_HOME) { $env:XDG_CONFIG_HOME } else { Join-Path $profileRoot ".config" }
$single = Get-KrabbPath "KRABB_HOME"
$krabbHome = if ($single) { $single } else { Join-Path $configRoot "krabb" }

# Deleting a folder that is not a Krabb home, such as the profile itself, would destroy user files.
$isHome = @("plugins.lock", "config.toml", "schema.json", "moved.json") |
    Where-Object { Test-Path -LiteralPath (Join-Path $krabbHome $_) -PathType Leaf }

# Without KRABB_HOME, Krabb keeps its settings roaming and the rest local, in folders it names
# after itself, so they are its own to remove. The one-folder home above may hold an older home.
$standard = @()
$data = $krabbHome
$cache = Join-Path $krabbHome "cache"

if (-not $single) {
    $roaming = if ($env:APPDATA) { $env:APPDATA } else { Join-Path $profileRoot "AppData\Roaming" }
    $data = Join-Path $env:LOCALAPPDATA "Krabb"
    $cache = Join-Path $data "cache"
    $standard = @((Join-Path $roaming "Krabb"), $data)
}

# Every home folder that exists; the one-folder home only when it is Krabb's.
$folders = @(@($(if ($isHome) { $krabbHome })) + $standard |
    Where-Object { $_ -and (Test-Path -LiteralPath $_) } | Select-Object -Unique)

if ($Purge -and -not $Yes) {
    if ([Console]::IsInputRedirected) { Stop-Uninstall "Confirm -Purge with -Yes when no terminal is available." }
    Write-Output "Purging deletes the Krabb home with its plugins, settings, credentials, and"
    Write-Output "conversations, its credential entry, and the stores Krabb created elsewhere."

    if ($folders.Count -gt 0) {
        Write-Output "The home is in:"
        $folders | ForEach-Object { Write-Output "  $_" }
    }
    $answer = Read-Host "Purge Krabb? [y/N]"
    if ($answer -notmatch '^(y|yes)$') { Stop-Uninstall "Nothing was removed." }
    $script:spaced = $true
}

function Remove-Krabb([string] $Path) {
    if (-not $Path -or -not (Test-Path -LiteralPath $Path)) { return }

    try {
        Remove-Item -LiteralPath $Path -Recurse -Force
    } catch {
        # A daemon running as another account, such as an earlier service, hides its path from
        # this user, so only an administrator can end it.
        Stop-Uninstall ("Could not remove $Path, which is still in use. End krabb-daemon.exe in " +
            "Task Manager, or run this again as an administrator.")
    }

    $removed.Add($Path)
}

# A file Krabb saves atomically, with its lock and the sidecars of an interrupted save.
function Remove-Store([string] $Path) {
    if (-not $Path) { return }
    if (-not [IO.Path]::IsPathRooted($Path)) {
        $kept.Add("$Path, because it is not an absolute path")
        return
    }

    $directory = Split-Path $Path
    $name = Split-Path $Path -Leaf
    Remove-Krabb $Path

    foreach ($sidecar in "$Path-wal", "$Path-shm", "$Path-journal", (Join-Path $directory ".$name.lock")) {
        Remove-Krabb $sidecar
    }

    foreach ($pattern in "tmp", "backup", "txn", "live") {
        Get-ChildItem -LiteralPath $directory -Force -Filter ".$name.$pattern-*" -ErrorAction SilentlyContinue |
            ForEach-Object { Remove-Krabb $_.FullName }
    }
}

# The memory store keeps its index, a lock named with the extension replaced, and one
# folder of records per scope, named by a 64-character hash, next to the index.
function Remove-Memory([string] $Path) {
    Remove-Store $Path
    if (-not $Path -or -not [IO.Path]::IsPathRooted($Path)) { return }

    $directory = Split-Path $Path
    $name = Split-Path $Path -Leaf
    if ([IO.Path]::HasExtension($name)) {
        Remove-Krabb (Join-Path $directory ([IO.Path]::ChangeExtension($name, "lock")))
    }

    $records = Join-Path $directory "records"
    Get-ChildItem -LiteralPath $records -Directory -ErrorAction SilentlyContinue |
        Where-Object { $_.Name -cmatch '^[0-9a-f]{64}$' } |
        ForEach-Object { Remove-Krabb $_.FullName }

    if ((Test-Path -LiteralPath $records) -and -not (Get-ChildItem -LiteralPath $records -Force)) {
        Remove-Item -LiteralPath $records -Force
    }
}

# Read before the home goes: the exact credential entry of every credentials file. The service
# can keep its own copy with its own entry, next to the home's file or a custom one.
$serviceCredentials = Get-KrabbPath "KRABB_CREDENTIALS"
$entries = [Collections.Generic.List[string]]::new()

foreach ($credentials in $serviceCredentials, $env:KRABB_CREDENTIALS, (Join-Path $krabbHome "credentials.json")) {
    if (-not $credentials -or -not (Test-Path -LiteralPath $credentials -PathType Leaf)) { continue }

    try {
        $envelope = Get-Content -Raw -LiteralPath $credentials | ConvertFrom-Json
        $entry = "credentials:$($envelope.key_id)"
        if ($envelope.backend -eq "keyring" -and $entry -match '^credentials:[0-9a-fA-F]{64}$' -and
            -not $entries.Contains($entry)) {
            $entries.Add($entry)
        }
    } catch {
        continue
    }
}

if ($owned) {
    if (Test-Path -LiteralPath $krabb) { Invoke-Tool $krabb @("service", "uninstall", "--yes") | Out-Null }

    if (Get-Service -Name Krabb -ErrorAction SilentlyContinue) {
        Invoke-Tool "sc.exe" @("stop", "Krabb") | Out-Null
        if (-not (Invoke-Tool "sc.exe" @("delete", "Krabb")).Ok) {
            Stop-Uninstall "Could not remove the Krabb service; run this again as an administrator."
        }
    }

    $removed.Add("the Krabb service")
    Remove-Krabb $definition
    Remove-Store "$definition.credentials.json"
    Remove-Store "$definition.credentials.json.new"
}

if ($ownedTask) {
    if (Test-Path -LiteralPath $krabb) { Invoke-Tool $krabb @("service", "uninstall", "--yes") | Out-Null }

    if (Get-ScheduledTask -TaskName Krabb -ErrorAction SilentlyContinue) {
        Invoke-Tool "schtasks.exe" @("/End", "/TN", "Krabb") | Out-Null
        Invoke-Tool "schtasks.exe" @("/Delete", "/TN", "Krabb", "/F") | Out-Null
    }

    $removed.Add("the Krabb logon task")
}

# A daemon started by hand keeps running, so stop the ones started from this installation only. A
# supervising daemon starts its child again, so this repeats until none is left.
$deadline = (Get-Date).AddSeconds(10)

do {
    $running = @(Get-Process -Name krabb-daemon -ErrorAction SilentlyContinue |
        Where-Object { $_.Path -and [string]::Equals($_.Path, $daemon, [StringComparison]::OrdinalIgnoreCase) })

    foreach ($process in $running) {
        Stop-Process -Id $process.Id -Force -ErrorAction SilentlyContinue
        $process.WaitForExit(2000) | Out-Null
    }
} while ($running.Count -gt 0 -and (Get-Date) -lt $deadline)

Remove-Krabb $krabb
Remove-Krabb $daemon
Remove-Krabb (Join-Path $bin ".krabb-channel.json")

foreach ($folder in $bin, (Split-Path $bin)) {
    if ((Test-Path -LiteralPath $folder) -and -not (Get-ChildItem -LiteralPath $folder -Force)) {
        Remove-Krabb $folder
    }
}

if (-not $env:KRABB_KEEP_PATH) {
    # Read and write the raw value, so entries such as %USERPROFILE%\bin stay unexpanded.
    $variables = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey("Environment")
    try {
        $path = [string]$variables.GetValue("Path", "", "DoNotExpandEnvironmentNames")
        $entries = $path -split ";"

        if ($entries -contains $bin) {
            $variables.SetValue("Path", (($entries | Where-Object { $_ -and $_ -ne $bin }) -join ";"), "ExpandString")
            [Environment]::SetEnvironmentVariable("KRABB_PATH_REFRESH", "1", "User")
            [Environment]::SetEnvironmentVariable("KRABB_PATH_REFRESH", $null, "User")
            $removed.Add("$bin from your user PATH")
        }
    } finally {
        $variables.Close()
    }
}

if ($isHome) {
    Remove-Krabb (Join-Path $krabbHome "cache")
    Get-ChildItem -LiteralPath (Join-Path $krabbHome "updates") -Directory -Filter "v*" -ErrorAction SilentlyContinue |
        ForEach-Object { Remove-Krabb $_.FullName }
} elseif (Test-Path -LiteralPath $krabbHome) {
    $kept.Add("$krabbHome, because it does not look like a Krabb home")
}

# Caches and staged updates go even when the home stays, as they do from a one-folder home.
if ($standard.Count -gt 0) {
    Remove-Krabb $cache
    Get-ChildItem -LiteralPath (Join-Path $data "updates") -Directory -Filter "v*" -ErrorAction SilentlyContinue |
        ForEach-Object { Remove-Krabb $_.FullName }
}

if ($Purge) {
    # Stores at custom paths are files Krabb created; folders such as KRABB_ROOT are not.
    foreach ($name in "KRABB_DB", "KRABB_CREDENTIALS", "KRABB_CREDENTIALS_KEY", "KRABB_TIMER") {
        Remove-Store (Get-KrabbPath $name)
    }

    Remove-Store $env:KRABB_CREDENTIALS
    Remove-Memory (Get-KrabbPath "KRABB_MEMORY")

    $folders | ForEach-Object { Remove-Krabb $_ }

    foreach ($entry in $entries) {
        if ((Invoke-Tool "cmdkey.exe" @("/delete:$entry.$label")).Ok) {
            $removed.Add("the $entry credential entry")
        }
    }
}

$custom = "KRABB_CONFIG_DIR", "KRABB_DATA_DIR", "KRABB_STATE_DIR", "KRABB_CACHE_DIR", "KRABB_RUNTIME_DIR"

foreach ($name in @("KRABB_ROOT", "KRABB_MEDIA", "KRABB_CODEX_HOME") + $custom) {
    $value = Get-KrabbPath $name
    if ($value -and (Test-Path -LiteralPath $value)) { $kept.Add("$value from $name") }
}

Start-Section
if ($removed.Count -gt 0) {
    Write-Uninstall "Removed:"
    $removed | ForEach-Object { Write-Output "  $_" }
} else {
    Write-Uninstall "Krabb was not found, so nothing was removed."
}

if ($kept.Count -gt 0) {
    Start-Section
    Write-Uninstall "Kept:"
    $kept | ForEach-Object { Write-Output "  $_" }
}

$left = @($folders | Where-Object { Test-Path -LiteralPath $_ })

if (-not $Purge -and $left.Count -gt 0) {
    Start-Section
    Write-Uninstall "Kept the Krabb home with your plugins, settings, credentials, and conversations, in:"
    $left | ForEach-Object { Write-Output "  $_" }
    Write-Uninstall "Remove them too with ``uninstall.ps1 -Purge``."
}

Start-Section
Write-Uninstall "Remove KRABB_* secrets set in your environment, and revoke keys where they were issued."
