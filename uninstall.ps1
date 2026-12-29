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
$launcher = Join-Path $bin "krabb-launcher.exe"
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
    # The registry has the same names in every language, unlike what sc.exe prints.
    $key = "HKLM:\SYSTEM\CurrentControlSet\Services\Krabb"
    $image = (Get-ItemProperty -Path $key -Name ImagePath -ErrorAction SilentlyContinue).ImagePath
    $runs = if ($image -match '^\s*"([^"]+)"') { $Matches[1] } else { "" }

    if ($runs -and [string]::Equals($runs, $daemon, [StringComparison]::OrdinalIgnoreCase)) {
        $owned = $true
        $values = (Get-ItemProperty -Path $key -Name Environment -ErrorAction SilentlyContinue).Environment

        foreach ($entry in @($values)) {
            if ($entry -match '^(KRABB_[A-Z_]+)=(.*)$') { $environment[$Matches[1]] = $Matches[2] }
        }
    } else {
        $kept.Add("the Krabb service, which runs $(if ($runs) { $runs } else { 'another installation' })")
    }
}

# Without an administrator the background service is a logon task, whose launcher starts the
# daemon again when it ends, so only a task that runs this installation's launcher, or its daemon
# as earlier releases did, is this installation's.
$task = Get-ScheduledTask -TaskName Krabb -ErrorAction SilentlyContinue
$taskRuns = if ($task) {
    (@($task.Actions) | ForEach-Object { "$($_.Execute) $($_.Arguments)" }) -join " "
} else {
    ""
}
$ownedTask = [bool]$task -and ($launcher, $daemon | Where-Object {
    $taskRuns.IndexOf($_, [StringComparison]::OrdinalIgnoreCase) -ge 0
})

if ($task -and -not $ownedTask) { $kept.Add("the Krabb logon task, which runs another installation") }

# The installed service names the home and stores this installation really uses.
function Get-KrabbPath([string] $Name) {
    if ($environment.ContainsKey($Name)) { return $environment[$Name] }
    return [Environment]::GetEnvironmentVariable($Name)
}

$krabbHome = Get-KrabbPath "KRABB_HOME"
$forwarded = $null

# A home moved to the standard folders leaves a marker in its old folder that sends KRABB_HOME
# on, as Krabb itself follows it, so an older service or profile still finds the real home.
if ($krabbHome -and (Test-Path -LiteralPath (Join-Path $krabbHome "moved.json")) -and
    ((Test-Path -LiteralPath (Join-Path $krabbHome "moved.settled")) -or
        (Test-Path -LiteralPath (Join-Path $krabbHome "updates\recovery\point.json")))) {
    $forwarded = $krabbHome
    $krabbHome = $null
}

# Deleting a folder that is not a Krabb home, such as the profile itself, would destroy user files.
function Test-KrabbHome([string] $Path) {
    $markers = "plugins.lock", "config.toml", "schema.json", "moved.json"
    return [bool]($markers | Where-Object { Test-Path -LiteralPath (Join-Path $Path $_) -PathType Leaf })
}

# Krabb keeps its settings roaming and the rest local, in folders it names after itself.
$roaming = if ($env:APPDATA) { $env:APPDATA } else { Join-Path $profileRoot "AppData\Roaming" }
$local = Join-Path $env:LOCALAPPDATA "Krabb"
$standard = [ordered]@{
    DATA = $local; CONFIG = (Join-Path $roaming "Krabb"); STATE = $local
    CACHE = (Join-Path $local "cache"); RUNTIME = (Join-Path $local "run")
}

$folders = [Collections.Generic.List[string]]::new()
$moved = [Collections.Generic.List[string]]::new()
$own = @{}
$resolved = @{}
$isHome = $krabbHome -and (Test-KrabbHome $krabbHome)

# A home folder Krabb may delete, unless it sits inside one already listed.
function Add-Folder([string] $Path) {
    if (-not $Path -or -not (Test-Path -LiteralPath $Path)) { return }

    foreach ($folder in $folders) {
        if ($Path -eq $folder -or $Path.StartsWith("$folder\", [StringComparison]::OrdinalIgnoreCase)) {
            return
        }
    }

    $folders.Add($Path)
}

# Each kind lives where its variable says, else in KRABB_HOME, else in its standard folder, as
# Krabb resolves it. A variable that moves a kind elsewhere names a folder that may hold anything.
foreach ($kind in $standard.Keys) {
    $variable = "KRABB_$($kind)_DIR"
    $value = Get-KrabbPath $variable

    # A one-folder home keeps its cache and runtime files in folders of their own inside it.
    if (-not $value -and $krabbHome) {
        $value = switch ($kind) {
            "CACHE" { Join-Path $krabbHome "cache" }
            "RUNTIME" { Join-Path $krabbHome "run" }
            default { $krabbHome }
        }
    }

    if (-not $value) { $value = $standard[$kind] }

    $below = $isHome -and
        $value.StartsWith("$krabbHome\", [StringComparison]::OrdinalIgnoreCase)

    # What follows the home must stay below it: a `..` there climbs out again, so the path
    # only starts like the home and may end anywhere.
    $climbs = $below -and (($value.Substring($krabbHome.Length) -split '[\\/]') -contains '..')

    $inside = $isHome -and ($value -eq $krabbHome -or ($below -and -not $climbs))

    # A cache that is the home itself is no cache: emptying it would take the data along.
    # Compared as full paths, since `home\.` is the home under another spelling.
    $isWholeHome = $isHome -and ([IO.Path]::GetFullPath($value).TrimEnd('\', '/') -eq
        [IO.Path]::GetFullPath($krabbHome).TrimEnd('\', '/'))

    if ($kind -eq 'cache' -and $isWholeHome) { $inside = $false }

    if ($value -eq $standard[$kind] -or $inside) {
        Add-Folder $value
        $own[$kind] = $true
    } else {
        if (Get-KrabbPath $variable) { $moved.Add($variable) }
        $own[$kind] = $false
    }

    $resolved[$kind] = $value
}

# Without KRABB_HOME the standard folders belong to this person's default home, even those a
# variable moved a kind away from. With it they may hold another home, so they stay.
if (-not $krabbHome) { $standard.Values | ForEach-Object { Add-Folder $_ } }

# An earlier home may still sit in the one-folder place Krabb used before the standard folders.
# Krabb ignores a relative XDG_CONFIG_HOME, as the XDG specification asks.
$configRoot = if ($env:XDG_CONFIG_HOME -and [IO.Path]::IsPathRooted($env:XDG_CONFIG_HOME)) {
    $env:XDG_CONFIG_HOME
} else {
    Join-Path $profileRoot ".config"
}

foreach ($folder in (Join-Path $configRoot "krabb"), $forwarded) {
    if ($folder -and -not $krabbHome -and (Test-KrabbHome $folder)) { Add-Folder $folder }
}

# A move that is not finished yet keeps a full copy of the home in its old folder, which the
# record in the new data folder names.
$record = Join-Path $resolved["DATA"] "migrated.json"

if ($own["DATA"] -and (Test-Path -LiteralPath $record -PathType Leaf)) {
    try {
        $from = (Get-Content -LiteralPath $record -Raw | ConvertFrom-Json).from
        if ($from -and (Test-KrabbHome $from)) { Add-Folder $from }
    } catch {
        $kept.Add("the folder $record names, because the record could not be read")
    }
}

if ($krabbHome -and (Test-Path -LiteralPath $krabbHome) -and -not $isHome) {
    $kept.Add("$krabbHome, because it does not look like a Krabb home")
}

# The local folder also holds the default binaries, which may belong to another installation.
$sharedBin = Join-Path $local "bin"
$keepBin = -not [string]::Equals($sharedBin, $bin, [StringComparison]::OrdinalIgnoreCase)

# A folder holding only binaries is no home to report or keep.
function Test-HomeContent([string] $Path) {
    return [bool](Get-ChildItem -LiteralPath $Path -Force -ErrorAction SilentlyContinue |
        Where-Object { $_.FullName -ne $sharedBin })
}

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

    # Windows keeps an executable locked for a moment after its process ends, so a removal
    # retries for a few seconds before it reports the file as in use.
    $deadline = (Get-Date).AddSeconds(10)

    while ($true) {
        try {
            Remove-Item -LiteralPath $Path -Recurse -Force
            break
        } catch {
            # A daemon running as another account, such as an earlier service, hides its path
            # from this user, so only an administrator can end it.
            if ((Get-Date) -ge $deadline) {
                Stop-Uninstall ("Could not remove $Path, which is still in use. End " +
                    "krabb-daemon.exe in Task Manager, or run this again as an administrator.")
            }

            Start-Sleep -Milliseconds 500
        }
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

# A kept data folder keeps the key its credentials need.
$dataCredentials = if ($own["DATA"]) { Join-Path $resolved["DATA"] "credentials.json" }

foreach ($credentials in $serviceCredentials, $env:KRABB_CREDENTIALS, $dataCredentials) {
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

# Stopping a daemon that does not answer waits for it, so say why nothing is printed yet.
if ($owned -or $ownedTask) {
    Start-Section
    Write-Uninstall "Stopping the background service, which can take up to a minute."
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
# launcher, or an earlier release's supervising daemon, starts its daemon again, so this repeats
# until none is left.
$deadline = (Get-Date).AddSeconds(10)

do {
    $running = @(Get-Process -Name krabb-launcher, krabb-daemon -ErrorAction SilentlyContinue |
        Where-Object { $_.Path -and ($launcher, $daemon -contains $_.Path) })

    foreach ($process in $running) {
        Stop-Process -Id $process.Id -Force -ErrorAction SilentlyContinue
        $process.WaitForExit(2000) | Out-Null
    }
} while ($running.Count -gt 0 -and (Get-Date) -lt $deadline)

Remove-Krabb $krabb
Remove-Krabb $daemon
Remove-Krabb $launcher
Remove-Krabb (Join-Path $bin ".krabb-channel.json")

foreach ($folder in $bin, (Split-Path $bin)) {
    if ((Test-Path -LiteralPath $folder) -and -not (Get-ChildItem -LiteralPath $folder -Force)) {
        Remove-Krabb $folder
    }
}

# The admin task `krabb init preset` registered for this account runs as SYSTEM from folders
# only administrators may change, so only an administrator removes them.
$sid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
$programData = [Environment]::GetFolderPath("CommonApplicationData")

if ($sid -and $programData) {
    $adminName = "Krabb Elevation $sid"
    $adminRoot = Join-Path $programData "krabb-elevation"
    $adminRequests = Join-Path $adminRoot "requests\$sid"
    $adminAnswers = Join-Path $adminRoot "answers\$sid"
    $adminTask = Get-ScheduledTask -TaskName $adminName -ErrorAction SilentlyContinue

    # The task names, quoted, the folder of the Krabb it serves, so another installation's stays.
    # One registered before Krabb recorded its folder names none and is this one's.
    $adminRuns = (@($adminTask.Actions) | ForEach-Object { $_.Arguments }) -join " "
    $served = if ($adminRuns -match '"([^"]+)"') { $Matches[1] -replace '^\\\\\?\\', '' } else { "" }
    $adminOwned = -not $served -or [string]::Equals($served.TrimEnd("\"), $bin.TrimEnd("\"),
        [StringComparison]::OrdinalIgnoreCase)

    $principal = [Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()
    $administrator = $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
    $present = $adminTask -or (Test-Path -LiteralPath $adminRequests)

    if ($present -and -not $adminOwned) {
        $kept.Add("the $adminName task, which serves the Krabb at $served")
    } elseif ($present -and $administrator) {
        if ($adminTask -and (Invoke-Tool "schtasks.exe" @("/Delete", "/TN", $adminName, "/F")).Ok) {
            $removed.Add("the $adminName task")
        }

        Remove-Krabb $adminRequests
        Remove-Krabb $adminAnswers

        # The program folder and the folders above serve every account's task, so they go
        # with the last account's.
        $parents = (Join-Path $adminRoot "requests"), (Join-Path $adminRoot "answers")
        $others = $parents | Where-Object {
            (Test-Path -LiteralPath $_) -and (Get-ChildItem -LiteralPath $_ -Force)
        }

        if (-not $others) {
            $parents | ForEach-Object { Remove-Krabb $_ }
            Remove-Krabb (Join-Path $adminRoot "bin")

            if ((Test-Path -LiteralPath $adminRoot) -and -not (Get-ChildItem -LiteralPath $adminRoot -Force)) {
                Remove-Krabb $adminRoot
            }
        }
    } elseif ($present) {
        $kept.Add("the $adminName task; an administrator removes it with " +
            "``schtasks /Delete /TN `"$adminName`" /F`` and " +
            "``Remove-Item -LiteralPath `"$adminRequests`", `"$adminAnswers`" -Recurse -Force``")
    }
}

if (-not $env:KRABB_KEEP_PATH) {
    # Read and write the raw value, so entries such as %USERPROFILE%\bin stay unexpanded.
    $variables = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey("Environment")
    try {
        $path = [string]$variables.GetValue("Path", "", "DoNotExpandEnvironmentNames")
        $pathEntries = $path -split ";"

        if ($pathEntries -contains $bin) {
            $remaining = $pathEntries | Where-Object { $_ -and $_ -ne $bin }
            $variables.SetValue("Path", ($remaining -join ";"), "ExpandString")
            [Environment]::SetEnvironmentVariable("KRABB_PATH_REFRESH", "1", "User")
            [Environment]::SetEnvironmentVariable("KRABB_PATH_REFRESH", $null, "User")
            $removed.Add("$bin from your user PATH")
        }
    } finally {
        $variables.Close()
    }
}

# Caches and staged updates go even when the home stays.
if ($own["CACHE"]) { Remove-Krabb $resolved["CACHE"] }

if ($own["DATA"]) {
    Get-ChildItem -LiteralPath (Join-Path $resolved["DATA"] "updates") -Directory -Filter "v*" -ErrorAction SilentlyContinue |
        ForEach-Object { Remove-Krabb $_.FullName }
}

if ($Purge) {
    # Stores at custom paths are files Krabb created; folders such as KRABB_ROOT are not.
    foreach ($name in "KRABB_DB", "KRABB_CREDENTIALS", "KRABB_CREDENTIALS_KEY", "KRABB_TIMER") {
        Remove-Store (Get-KrabbPath $name)
    }

    Remove-Store $env:KRABB_CREDENTIALS
    Remove-Memory (Get-KrabbPath "KRABB_MEMORY")

    foreach ($folder in $folders) {
        # Another installation's binaries in the shared local folder stay with their PATH entry.
        if ($keepBin -and $folder -eq $local -and (Test-Path -LiteralPath $sharedBin)) {
            Get-ChildItem -LiteralPath $folder -Force | Where-Object { $_.FullName -ne $sharedBin } |
                ForEach-Object { Remove-Krabb $_.FullName }
        } else {
            Remove-Krabb $folder
        }
    }

    foreach ($entry in $entries) {
        if ((Invoke-Tool "cmdkey.exe" @("/delete:$entry.$label")).Ok) {
            $removed.Add("the $entry credential entry")
        }
    }
}

foreach ($name in @("KRABB_ROOT", "KRABB_MEDIA", "KRABB_CODEX_HOME") + $moved) {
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

$left = @($folders | Where-Object { (Test-Path -LiteralPath $_) -and (Test-HomeContent $_) })

if (-not $Purge -and $left.Count -gt 0) {
    Start-Section
    Write-Uninstall "Kept the Krabb home with your plugins, settings, credentials, and conversations, in:"
    $left | ForEach-Object { Write-Output "  $_" }
    Write-Uninstall "Remove them too with ``uninstall.ps1 -Purge``."
}

Start-Section
Write-Uninstall "Remove KRABB_* secrets set in your environment, and revoke keys where they were issued."
