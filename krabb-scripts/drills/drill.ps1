# Steps of the Install and Update drills on Windows. Each step reads and extends the job
# environment through GITHUB_ENV and GITHUB_PATH, so the workflow lists them as named steps.
param([Parameter(Mandatory = $true)][string] $Step)

$ErrorActionPreference = "Stop"

function Invoke-Krabb {
  $output = krabb @args
  if ($LASTEXITCODE -ne 0) { throw "krabb $args failed: $output" }
  return ($output | Out-String | ConvertFrom-Json)
}

function Invoke-Native([string] $Failure, [scriptblock] $Command) {
  $clock = [Diagnostics.Stopwatch]::StartNew()
  & $Command
  $code = $LASTEXITCODE

  # Slow runners come close to the command limits, so each step shows what it took.
  Write-Host ("[{0:n1} s]{1}" -f $clock.Elapsed.TotalSeconds, "$Command".TrimEnd())
  if ($code -ne 0) { throw $Failure }
}

function Show-Logs {
  Get-ChildItem (Join-Path $env:KRABB_HOME "logs") -Filter *.log -ErrorAction SilentlyContinue |
    ForEach-Object { Get-Content $_.FullName -Tail 40 }
}

function Wait-Daemon([string] $State, [string[]] $Logs = @()) {
  for ($i = 0; $i -lt 60; $i++) {
    if ((Invoke-Krabb --json status).daemon -eq $State) { return }
    Start-Sleep -Seconds 1
  }

  if ($Logs) { Get-Content $Logs -ErrorAction SilentlyContinue } else { Show-Logs }
  throw "The daemon did not become $State."
}

function Get-Digest([string] $Path) {
  return (Get-FileHash $Path -Algorithm SHA256).Hash.ToLowerInvariant()
}

function Get-Sessions {
  return (Invoke-Krabb --json session list).items.id
}

function Get-State {
  $state = foreach ($file in "config.toml", "plugins.lock") {
    (Get-FileHash (Join-Path $env:KRABB_HOME $file) -Algorithm SHA256).Hash
  }

  return ($state -join ",")
}

function Get-Ready {
  return @((Invoke-Krabb --json status).plugin_states | Where-Object { $_.state -eq "ready" } |
    ForEach-Object { $_.id })
}

function Set-Home([bool] $Served) {
  $user = Join-Path $env:RUNNER_TEMP "user"
  New-Item -ItemType Directory -Force -Path $user | Out-Null
  "USERPROFILE=$user" >> $env:GITHUB_ENV
  "HOME=$user" >> $env:GITHUB_ENV
  "LOCALAPPDATA=$user\AppData\Local" >> $env:GITHUB_ENV
  "KRABB_HOME=$user\.krabb" >> $env:GITHUB_ENV
  "$user\AppData\Local\Krabb\bin" >> $env:GITHUB_PATH

  if ($Served) {
    $release = Join-Path $env:RUNNER_TEMP "release"
    "KRABB_RELEASE_BASE=$(([Uri]$release).AbsoluteUri.TrimEnd('/'))" >> $env:GITHUB_ENV
  }
}

function Install-Krabb {
  New-Item -ItemType Directory -Force -Path $env:LOCALAPPDATA | Out-Null

  # The installer runs no native command, so only its own `exit` sets this.
  $global:LASTEXITCODE = 0
  & (Join-Path $env:RUNNER_TEMP "installers\install.ps1")
  if ($LASTEXITCODE -ne 0) { throw "install.ps1 failed." }
}

function Install-Plugins {
  $plugins = $env:KRABB_PLUGINS | ConvertFrom-Json
  $failed = @()

  foreach ($id in $plugins) {
    krabb plugin install $id --yes
    if ($LASTEXITCODE -ne 0) { $failed += $id }
  }

  $installed = (Invoke-Krabb --json plugin list).items.id

  foreach ($id in $plugins) {
    if ($installed -notcontains $id) { $failed += "$id (not listed)" }
  }

  if ($failed.Count -gt 0) { throw "Plugins that did not install: $($failed -join ', ')" }
}

function Test-Health {
  Invoke-Native "krabb doctor failed after installing plugins." { krabb --json doctor | Out-Null }
  $healthy = @("needs setup", "configured", "ready")
  $items = (Invoke-Krabb --json plugin list).items
  $unhealthy = @($items | Where-Object { $_.health -notin $healthy })

  if ($unhealthy.Count -gt 0) {
    $names = $unhealthy | ForEach-Object { "$($_.id) ($($_.health))" }
    throw "Plugins that are not healthy: $($names -join ', ')"
  }
}

function Test-Daemon {
  $out = Join-Path $env:RUNNER_TEMP "daemon.out"
  $err = Join-Path $env:RUNNER_TEMP "daemon.err"

  function Start-Daemon {
    Start-Process krabb-daemon -PassThru -NoNewWindow -RedirectStandardOutput $out `
      -RedirectStandardError $err
  }

  $daemon = Start-Daemon
  Wait-Daemon "running" @($out, $err)
  Invoke-Krabb --json session new install-flow | Out-Null

  Stop-Process -Id $daemon.Id
  $daemon.WaitForExit()
  Wait-Daemon "stopped" @($out, $err)

  $daemon = Start-Daemon
  Wait-Daemon "running" @($out, $err)
  if ((Get-Sessions) -notcontains "install-flow") {
    throw "The session did not survive the restart."
  }

  Stop-Process -Id $daemon.Id
  $daemon.WaitForExit()
}

function Test-Service {
  $installed = Invoke-Krabb --json service install

  try {
    if (!(Test-Path $installed.path)) {
      throw "Service definition is missing at $($installed.path)."
    }

    $status = Invoke-Krabb --json service status
    if ($status.status -ne "installed") { throw "Service status reported '$($status.status)'." }

    Invoke-Native "krabb service start failed." { krabb service start }
    Wait-Daemon "running"
    Invoke-Krabb --json session new service-flow | Out-Null

    Invoke-Native "krabb service restart failed." { krabb service restart }
    Wait-Daemon "running"

    if ((Get-Sessions) -notcontains "service-flow") {
      throw "The session did not survive the service restart."
    }

    Invoke-Native "krabb service stop failed." { krabb service stop }
    Wait-Daemon "stopped"
  } catch {
    Show-Logs

    # Name the owner of every state file, since access to them is what fails here.
    Get-ChildItem $env:KRABB_HOME -Recurse -File -ErrorAction SilentlyContinue |
      Select-Object -First 60 |
      ForEach-Object { "{0}  {1}" -f (Get-Acl $_.FullName).Owner, $_.FullName }
    throw
  } finally {
    Invoke-Native "krabb service uninstall failed." { krabb service uninstall --yes }
  }

  if (Test-Path $installed.path) { throw "Service definition remains at $($installed.path)." }
  if (Get-Service -Name Krabb -ErrorAction SilentlyContinue) {
    throw "Windows still has the Krabb service."
  }
}

function Test-System {
  $bin = Join-Path $env:ProgramFiles "Krabb\bin"
  $krabb = Join-Path $bin "krabb.exe"
  $source = Join-Path $env:LOCALAPPDATA "Krabb\bin"

  New-Item -ItemType Directory -Force -Path $bin | Out-Null
  Copy-Item (Join-Path $source "krabb.exe"), (Join-Path $source "krabb-daemon.exe") $bin

  # An administrator's own terminal, with no per-user home set, as the runner's elevated shell is.
  $saved = Get-ChildItem Env: | Where-Object { $_.Name -like "KRABB_*" }
  $saved | ForEach-Object { Remove-Item "Env:$($_.Name)" }

  function Invoke-Admin {
    $output = & $krabb @args
    if ($LASTEXITCODE -ne 0) { throw "krabb $args failed: $output" }
    return ($output | Out-String | ConvertFrom-Json)
  }

  try {
    $unit = (Invoke-Admin --json service install --system).path
    Invoke-Admin --json init | Out-Null
    Invoke-Native "The system service did not start." { & $krabb service start }

    $state = ""
    for ($i = 0; $i -lt 60; $i++) {
      $state = (Invoke-Admin --json status).daemon
      if ($state -eq "running") { break }
      Start-Sleep -Seconds 1
    }

    if ($state -ne "running") { throw "The system daemon is $state, not running." }

    $doctor = Invoke-Admin --json doctor
    if ($doctor.mode -ne "system") { throw "Doctor did not report system mode." }

    # Only administrators, SYSTEM, and the service account reach the system home.
    $folder = $doctor.folders.config.path
    $access = (Get-Acl $folder).Access | ForEach-Object { $_.IdentityReference.Value }

    if ($access -notcontains "NT SERVICE\Krabb") { throw "The service cannot reach $folder." }
    if ($access -contains "BUILTIN\Users") { throw "Every user can reach $folder." }

    $config = Join-Path $folder "config.toml"
    $access = (Get-Acl $config).Access | ForEach-Object { $_.IdentityReference.Value }

    if ($access -notcontains "NT SERVICE\Krabb") { throw "The service cannot read $config." }

    Invoke-Native "The system service did not stop." { & $krabb service stop }
    Invoke-Native "The system service did not uninstall." { & $krabb service uninstall --yes }

    if (Test-Path $unit) { throw "Uninstall left $unit." }
    if (!(Test-Path $config)) { throw "Uninstall removed the system config." }

    if (Get-Service -Name Krabb -ErrorAction SilentlyContinue) {
      throw "Windows still has the Krabb service."
    }
  } catch {
    # Name who may reach each system folder, since access to them is what fails here.
    $data = Join-Path $env:ProgramData "Krabb"
    Get-ChildItem $data -Recurse -ErrorAction SilentlyContinue | Select-Object -First 40 |
      ForEach-Object { "{0}  {1}" -f (Get-Acl $_.FullName).AccessToString, $_.FullName }
    throw
  } finally {
    if (Get-Service -Name Krabb -ErrorAction SilentlyContinue) {
      & $krabb service uninstall --yes | Out-Null
    }

    $saved | ForEach-Object { Set-Item "Env:$($_.Name)" $_.Value }
  }
}

# Runs BODY with the variables in VALUES set, an empty value removing one, and restores them.
function Use-Environment([hashtable] $Values, [scriptblock] $Body) {
  $saved = @{}

  foreach ($name in $Values.Keys) {
    $saved[$name] = [Environment]::GetEnvironmentVariable($name)
    [Environment]::SetEnvironmentVariable($name, $Values[$name])
  }

  try {
    & $Body
  } finally {
    foreach ($name in $saved.Keys) { [Environment]::SetEnvironmentVariable($name, $saved[$name]) }
  }
}

function Test-Shell {
  $tools = Join-Path $env:KRABB_HOME "plugins\tools\bin\krabb-plugin-tools.exe"
  $archive = "krabb-plugin-tools-v*-$env:KRABB_TARGET.$env:KRABB_ARCHIVE"

  if (!(Get-ChildItem (Join-Path $env:RUNNER_TEMP "release") -Filter $archive)) {
    "The tools plugin comes from the published index; the host shell check is skipped."
    return
  }

  if (!(Test-Path $tools)) { throw "The tools plugin is not installed." }

  $workspace = Join-Path $env:RUNNER_TEMP "shell"
  New-Item -ItemType Directory -Force -Path $workspace | Out-Null

  # Ending with shutdown, as Krabb does, lets the command finish; closed input ends the plugin.
  $request = @(
    '{"jsonrpc":"2.0","id":1,"method":"shell_run","params":{"command":"cd > marker","approve":true}}',
    '{"jsonrpc":"2.0","id":2,"method":"shutdown"}'
  )

  # The process API writes plain UTF-8 lines and keeps the exit code, output, and error output
  # apart, which a PowerShell pipe to a native program does not promise.
  $start = [System.Diagnostics.ProcessStartInfo]::new($tools)
  $start.UseShellExecute = $false
  $start.RedirectStandardInput = $true
  $start.RedirectStandardOutput = $true
  $start.RedirectStandardError = $true
  $start.StandardInputEncoding = [System.Text.UTF8Encoding]::new($false)
  $start.Environment["KRABB_ROOT"] = $workspace
  $start.Environment["KRABB_SHELL"] = "ask"
  [void]$start.Environment.Remove("KRABB_SANDBOX_RUNTIME")
  [void]$start.Environment.Remove("KRABB_SANDBOX_IMAGE")

  $process = [System.Diagnostics.Process]::Start($start)
  $errors = $process.StandardError.ReadToEndAsync()
  $process.StandardInput.Write(($request -join "`n") + "`n")
  $process.StandardInput.Close()
  $output = $process.StandardOutput.ReadToEnd()
  $process.WaitForExit()

  $replies = $output -split "`n" | Where-Object { $_ -like '{*' } | ForEach-Object { $_ | ConvertFrom-Json }

  if (!($replies | Where-Object { $_.id -eq 1 -and $_.result.status -eq 0 })) {
    throw "The host shell did not run (exit $($process.ExitCode)): $output $($errors.Result)"
  }

  $marker = (Get-Content (Join-Path $workspace "marker") -Raw).Trim()

  if ($marker -ne (Resolve-Path $workspace).Path) {
    throw "The host shell ran in $marker, not in the workspace."
  }
}

function Test-Layout {
  $base = Join-Path $env:RUNNER_TEMP "layout"
  $legacy = Join-Path $base ".config\krabb"

  # A home from before rc.7 kept every kind in one folder; its person's folders stay in BASE.
  $person = @{
    HOME = $base
    USERPROFILE = $base
    XDG_CONFIG_HOME = $null
    LOCALAPPDATA = Join-Path $base "AppData\Local"
    APPDATA = Join-Path $base "AppData\Roaming"
  }

  Use-Environment ($person + @{ KRABB_HOME = $legacy }) {
    Invoke-Native "The one-folder home was not created." { krabb --json init | Out-Null }
  }

  $doctor = Use-Environment ($person + @{ KRABB_HOME = $null }) { Invoke-Krabb --json doctor }
  $data = $doctor.folders.data.path

  if ($data -eq $legacy) { throw "The first command left the home in $legacy." }

  if (!(Test-Path (Join-Path $data "migrated.json"))) {
    throw "The moved home has no record of the move."
  }
}

function Test-Provision {
  $folder = Join-Path $env:RUNNER_TEMP "provision"
  $saved = @{}

  $settings = @{
    KRABB_HOME = $folder
    KRABB_KEYRING = "0"
    KRABB_PROVISION_INSTALL = "0"
    KRABB_PROVISION_SERVICE = "0"
    KRABB_PLUGINS = "telegram"
    KRABB_OWNER_TELEGRAM = "123456789"
    KRABB_TELEGRAM_TOKEN = "123456:fixture-token"
  }

  foreach ($name in $settings.Keys) {
    $saved[$name] = [Environment]::GetEnvironmentVariable($name)
    [Environment]::SetEnvironmentVariable($name, $settings[$name])
  }

  try {
    Invoke-Native "The provisioning script did not finish." {
      pwsh -NoProfile -File ./krabb-scripts/provision.ps1
    }

    $items = (Invoke-Krabb --json plugin list).items
    $health = ($items | Where-Object { $_.id -eq "telegram" }).health

    if ($health -ne "configured") {
      throw "Provisioning left Telegram $health, not configured."
    }

    $config = Get-Content (Join-Path $folder "config.toml") -Raw

    if ($config -notmatch '(?m)^owner = "123456789"') {
      throw "Provisioning did not save the owner."
    }

    if ($config -notmatch '(?m)^preset = "standard"') {
      throw "Provisioning did not save the preset."
    }
  } finally {
    foreach ($name in $saved.Keys) { [Environment]::SetEnvironmentVariable($name, $saved[$name]) }
  }
}

# Whether AG-UI still holds its saved token: setup without the token in the environment
# keeps the saved one, and fails when there is none.
function Test-TokenKept {
  $output = krabb --json plugin setup ag-ui --from-env --no-activate
  if ($LASTEXITCODE -ne 0) { return $false }

  $changes = ($output | Out-String | ConvertFrom-Json).changes
  return @($changes | Where-Object { $_.name -eq "KRABB_AG_UI_TOKEN" -and $_.change -eq "kept" }).Count -gt 0
}

# Backs up a home holding configuration, a credential, plugin state, and a session, wipes
# the installation with its folders, installs again, and restores the backup onto it.
function Test-Backup {
  $backup = Join-Path $env:RUNNER_TEMP "backup"
  $out = Join-Path $env:RUNNER_TEMP "backup-daemon.out"
  $err = Join-Path $env:RUNNER_TEMP "backup-daemon.err"
  $env:KRABB_BACKUP_PASSPHRASE = "drill-passphrase"

  # A runner has no unlocked keyring, so the credential key lives in a file the wipe removes.
  $env:KRABB_KEYRING = "0"

  function Start-Daemon {
    Start-Process krabb-daemon -PassThru -NoNewWindow -RedirectStandardOutput $out `
      -RedirectStandardError $err
  }

  Invoke-Krabb --json config set backups.keep=3 | Out-Null
  Invoke-Native "krabb memory remember failed." {
    krabb memory remember drill "The backup drill keeps this." | Out-Null
  }

  # AG-UI's token needs no connection test, so setup reaches no outside service.
  $env:KRABB_AG_UI_TOKEN = "backup-drill-token-of-thirty-two-plus"
  Invoke-Krabb --json plugin setup ag-ui --from-env --no-activate | Out-Null
  Remove-Item Env:KRABB_AG_UI_TOKEN
  if (!(Test-TokenKept)) { throw "The credential was not saved." }

  # A running daemon makes the backup itself, as it does for people who never stop it.
  $daemon = Start-Daemon
  Wait-Daemon "running" @($out, $err)
  Invoke-Krabb --json session new backup-drill | Out-Null
  Invoke-Krabb --json backup create --to $backup --include-secrets | Out-Null

  Stop-Process -Id $daemon.Id
  $daemon.WaitForExit()
  Wait-Daemon "stopped" @($out, $err)

  $uninstaller = Join-Path $env:RUNNER_TEMP "installers\uninstall.ps1"
  Invoke-Native "uninstall.ps1 -Purge failed." { pwsh -NoProfile -File $uninstaller -Purge -Yes }
  if (Test-Path $env:KRABB_HOME) { throw "Purge left $env:KRABB_HOME." }

  Install-Krabb

  $result = Invoke-Krabb --json backup restore $backup --yes
  $result | ConvertTo-Json -Depth 4

  if ($result.sealed -ne $true -or @($result.missing).Count -gt 0) {
    throw "The restore did not bring back the credentials and every plugin."
  }

  Invoke-Native "krabb doctor failed after the restore." { krabb --json doctor | Out-Null }

  if ((Invoke-Krabb --json config get backups.keep) -ne 3) {
    throw "The configuration did not come back."
  }

  $memory = krabb memory show drill | Out-String
  if (!$memory.Contains("The backup drill keeps this.")) {
    throw "The memory plugin's state did not come back."
  }

  if (!(Test-TokenKept)) { throw "The sealed credential did not come back." }

  $daemon = Start-Daemon
  Wait-Daemon "running" @($out, $err)
  if ((Get-Sessions) -notcontains "backup-drill") { throw "The session did not come back." }

  Stop-Process -Id $daemon.Id
  $daemon.WaitForExit()
}

function Test-Uninstall {
  $bin = Join-Path $env:LOCALAPPDATA "Krabb\bin"

  Invoke-Krabb --json service install | Out-Null
  $uninstaller = Join-Path $env:RUNNER_TEMP "installers\uninstall.ps1"
  Invoke-Native "uninstall.ps1 failed." { pwsh -NoProfile -File $uninstaller }
  if (Get-Service -Name Krabb -ErrorAction SilentlyContinue) {
    throw "Uninstall left the Krabb service."
  }

  foreach ($path in "$bin\krabb.exe", "$bin\krabb-daemon.exe") {
    if (Test-Path $path) { throw "Uninstall left $path." }
  }

  if (!(Test-Path "$env:KRABB_HOME\config.toml")) { throw "Uninstall removed the configuration." }
  if (!(Test-Path "$env:KRABB_HOME\plugins")) { throw "Uninstall removed the plugins." }
  $path = [Environment]::GetEnvironmentVariable("Path", "User")
  if (($path -split ";") -contains $bin) { throw "Uninstall left $bin in the user PATH." }

  Invoke-Native "uninstall.ps1 -Purge failed." { pwsh -NoProfile -File $uninstaller -Purge -Yes }

  $left = @(Get-ChildItem $env:USERPROFILE -Recurse -Force -ErrorAction SilentlyContinue |
    Where-Object { $_.Name -like "*krabb*" })
  if ($left.Count -gt 0) { throw "Purge left: $($left.FullName -join ', ')" }
  if (Get-Service -Name Krabb -ErrorAction SilentlyContinue) {
    throw "Purge left the Krabb service."
  }
}

function New-Broken {
  $work = Join-Path $env:RUNNER_TEMP "work"
  $broken = Join-Path $env:RUNNER_TEMP "broken"
  New-Item -ItemType Directory -Force -Path $broken | Out-Null

  foreach ($release in "previous", "candidate") {
    $version = if ($release -eq "previous") { $env:KRABB_PREVIOUS } else { $env:KRABB_CANDIDATE }
    $archive = Get-CoreArchive (Join-Path $env:RUNNER_TEMP $release) $version
    $destination = Join-Path $work $release
    Expand-Archive -Path $archive -DestinationPath $destination -Force
    $package = (Get-ChildItem -Directory $destination | Select-Object -First 1).FullName
    $daemon = Join-Path $package "bin\krabb-daemon.exe"
    "KRABB_$($release.ToUpperInvariant())_DAEMON=$(Get-Digest $daemon)" >> $env:GITHUB_ENV
  }

  # whoami.exe never reports to the service manager, so the service cannot start. The broken
  # release serves both names, so a Krabb that reads either one finds it.
  Copy-Item "$env:SystemRoot\System32\whoami.exe" "$package\bin\krabb-daemon.exe" -Force
  $sums = @()

  foreach ($name in "krabb-v$env:KRABB_CANDIDATE-$env:KRABB_TARGET",
      "krabb-core-v$env:KRABB_CANDIDATE-$env:KRABB_TARGET") {
    Compress-Archive -Path $package -DestinationPath (Join-Path $broken "$name.zip") -Force
    $sums += "$(Get-Digest (Join-Path $broken "$name.zip"))  $name.zip"
  }

  $sums | Set-Content -Encoding ascii (Join-Path $broken "SHA256SUMS")
}

# Krabb's archive at VERSION in DIR. Releases before 0.2 publish it only under its old name.
function Get-CoreArchive([string] $Dir, [string] $Version) {
  $archive = Join-Path $Dir "krabb-v$Version-$env:KRABB_TARGET.zip"
  if (Test-Path $archive) { return $archive }

  return Join-Path $Dir "krabb-core-v$Version-$env:KRABB_TARGET.zip"
}

function Install-Previous {
  $release = Join-Path $env:RUNNER_TEMP "previous"
  $env:KRABB_RELEASE_BASE = ([Uri]$release).AbsoluteUri.TrimEnd('/')
  Install-Krabb

  $reported = (krabb --json version | ConvertFrom-Json).version
  if ($reported -ne $env:KRABB_PREVIOUS) { throw "Installed CLI reports '$reported'." }
}

function Set-Up {
  Invoke-Krabb --json init | Out-Null
  $flags = @("--yes")
  if ($env:KRABB_UNSTABLE -eq "true") { $flags += "--unstable" }

  foreach ($id in ($env:KRABB_PLUGINS | ConvertFrom-Json)) {
    Invoke-Native "krabb plugin install $id failed." { krabb plugin install $id @flags }
  }

  Invoke-Krabb --json service install | Out-Null
  Invoke-Native "krabb service start failed." { krabb service start }
  Wait-Daemon "running"
  Invoke-Krabb --json session new update-drill | Out-Null
  $ids = @((Invoke-Krabb --json plugin list).items.id | Sort-Object) -join ","
  Set-Content -Path (Join-Path $env:RUNNER_TEMP "plugins.ids") -Value $ids
  Set-Content -Path (Join-Path $env:RUNNER_TEMP "state") -Value (Get-State)
}

function Test-Restore {
  $env:KRABB_RELEASE_BASE = $env:KRABB_BROKEN_BASE

  $output = & {
    $ErrorActionPreference = "Continue"
    krabb --json update $env:KRABB_REQUESTED --yes 2>&1
  } | Out-String

  $code = $LASTEXITCODE
  Remove-Item Env:KRABB_RELEASE_BASE
  Write-Output $output

  if ($code -eq 0) { throw "The update succeeded although the new daemon cannot start." }
  if (!$output.Contains("so Krabb $env:KRABB_PREVIOUS was restored")) {
    throw "The update did not restore."
  }

  $reported = (krabb --json version | ConvertFrom-Json).version
  if ($reported -ne $env:KRABB_PREVIOUS) { throw "The CLI was not restored: '$reported'." }

  $daemon = Join-Path $env:LOCALAPPDATA "Krabb\bin\krabb-daemon.exe"
  if ((Get-Digest $daemon) -ne $env:KRABB_PREVIOUS_DAEMON) {
    throw "The daemon binary was not restored."
  }

  Wait-Daemon "running"
  if ($null -ne (Invoke-Krabb --json status).recovery) { throw "The recovery point remains." }

  $saved = (Get-Content (Join-Path $env:RUNNER_TEMP "state") -Raw).Trim()
  if ((Get-State) -ne $saved) { throw "The configuration or plugin lock was not restored." }

  $ids = @((Invoke-Krabb --json plugin list).items.id | Sort-Object) -join ","
  $saved = (Get-Content (Join-Path $env:RUNNER_TEMP "plugins.ids") -Raw).Trim()
  if ($ids -ne $saved) { throw "The plugins changed: $ids." }

  if ((Get-Sessions) -notcontains "update-drill") {
    throw "The session did not survive the restore."
  }
}

function Update-Candidate {
  $before = Get-Ready

  $detached = (Invoke-Krabb --json plugin list).items |
    Where-Object {
      $before -contains $_.id -and @($_.capabilities | Where-Object { $_ -ne "client" }).Count -gt 0
    } |
    Select-Object -First 1 -ExpandProperty id

  if (!$detached) { throw "No plugin is loaded, so none can stay detached." }
  Invoke-Krabb --json plugin detach $detached | Out-Null
  Write-Output "Detached $detached; ready before the update: $($before -join ', ')."

  $env:KRABB_RELEASE_BASE = $env:KRABB_CANDIDATE_BASE
  $result = Invoke-Krabb --json update $env:KRABB_REQUESTED --yes
  Remove-Item Env:KRABB_RELEASE_BASE
  $result | ConvertTo-Json -Depth 8

  if ($result.status -ne "updated" -or $result.version -ne $env:KRABB_CANDIDATE) {
    throw "The update result is not an update to $env:KRABB_CANDIDATE."
  }

  if (@($result.unloaded).Where({ $_ }).Count -gt 0) {
    throw "Plugins were not loaded: $($result.unloaded)."
  }

  $reported = (krabb --json version | ConvertFrom-Json).version
  if ($reported -ne $env:KRABB_CANDIDATE) { throw "The CLI was not replaced: '$reported'." }

  $daemon = Join-Path $env:LOCALAPPDATA "Krabb\bin\krabb-daemon.exe"
  if ((Get-Digest $daemon) -ne $env:KRABB_CANDIDATE_DAEMON) {
    throw "The daemon binary was not replaced."
  }

  $status = Invoke-Krabb --json status
  if ($status.daemon -ne "running") { throw "The service is not running." }

  # A release before 0.1.0-rc.9 ran the daemon as LocalService; the update moves it to the person.
  if (Get-Service -Name Krabb -ErrorAction SilentlyContinue) {
    throw "The update kept the Windows Service."
  }

  $owners = @(
    Get-CimInstance Win32_Process -Filter "Name = 'krabb-daemon.exe'" |
      Invoke-CimMethod -MethodName GetOwner |
      ForEach-Object { $_.User }
  )

  if ($owners.Count -eq 0 -or @($owners | Where-Object { $_ -ne $env:USERNAME }).Count -gt 0) {
    throw "The daemon does not run as $env:USERNAME, but as: $($owners -join ', ')."
  }

  if ($status.recovery.accepted -ne $true -or $status.recovery.from -ne $env:KRABB_PREVIOUS) {
    throw "The recovery point was not kept."
  }

  $after = Get-Ready
  Write-Output "Ready after the update: $($after -join ', ')."

  $lost = @($before | Where-Object { $_ -ne $detached -and $after -notcontains $_ })
  if ($lost.Count -gt 0) {
    throw "Plugins loaded before the update are not loaded: $($lost -join ', ')."
  }
  if ($after -contains $detached) {
    throw "The detached plugin $detached was attached by the update."
  }
  if ((Get-Sessions) -notcontains "update-drill") {
    throw "The session did not survive the update."
  }

  Invoke-Krabb --json plugin attach $detached | Out-Null
  if ((Get-Ready) -notcontains $detached) {
    throw "The detached plugin $detached did not attach again."
  }
}

function Test-Rollback {
  $daemon = Join-Path $env:LOCALAPPDATA "Krabb\bin\krabb-daemon.exe"

  Invoke-Native "krabb service stop failed." { krabb service stop }
  Wait-Daemon "stopped"

  for ($i = 0; $i -lt 30; $i++) {
    try {
      Copy-Item "$env:SystemRoot\System32\whoami.exe" $daemon -Force
      break
    } catch {
      if ($i -eq 29) { throw }
      Start-Sleep -Seconds 1
    }
  }

  krabb service start
  Start-Sleep -Seconds 15
  if ((Invoke-Krabb --json status).daemon -ne "stopped") {
    throw "The daemon started although it cannot."
  }

  $rollback = Join-Path $env:KRABB_HOME "updates\recovery\bin\0\krabb.exe"
  if (!(Test-Path $rollback)) { throw "The recovery point has no krabb binary." }
  $output = & $rollback --json update --rollback --yes
  if ($LASTEXITCODE -ne 0) { throw "Rollback failed: $output" }
  $result = $output | Out-String | ConvertFrom-Json
  $result | ConvertTo-Json

  if ($result.status -ne "restored" -or $result.version -ne $env:KRABB_PREVIOUS) {
    throw "The rollback result is not a restore of $env:KRABB_PREVIOUS."
  }

  $reported = (krabb --json version | ConvertFrom-Json).version
  if ($reported -ne $env:KRABB_PREVIOUS) { throw "The CLI was not restored: '$reported'." }
  if ((Get-Digest $daemon) -ne $env:KRABB_PREVIOUS_DAEMON) {
    throw "The daemon binary was not restored."
  }
  Wait-Daemon "running"

  if ((Get-Sessions) -notcontains "update-drill") {
    throw "The session did not survive the rollback."
  }

  if ($null -ne (Invoke-Krabb --json status).recovery) {
    Get-ChildItem (Join-Path $env:KRABB_HOME "updates\recovery") -Recurse -Force |
      Select-Object -First 60 | ForEach-Object { $_.FullName }
    throw "The recovery point remains after the rollback."
  }
}

switch ($Step) {
  "install-home" { Set-Home $true }
  "install" { Install-Krabb }

  "version" {
    $reported = (krabb --json version | ConvertFrom-Json).version
    if ($reported -ne $env:KRABB_EXPECTED) { throw "Installed CLI reports '$reported'." }
  }

  "init" { Invoke-Native "krabb init failed." { krabb --json init } }
  "doctor" { Invoke-Native "krabb doctor failed." { krabb --json doctor } }
  "status" { Invoke-Native "krabb status failed." { krabb --json status } }
  "plugins" { Install-Plugins }
  "health" { Test-Health }
  "daemon" { Test-Daemon }
  "service" { Test-Service }
  "system" { Test-System }
  "shell" { Test-Shell }
  "layout" { Test-Layout }
  "provision" { Test-Provision }
  "backup" { Test-Backup }
  "uninstall" { Test-Uninstall }
  "broken" { New-Broken }
  "update-home" { Set-Home $false }
  "previous" { Install-Previous }
  "setup" { Set-Up }
  "restore" { Test-Restore }
  "update" { Update-Candidate }
  "rollback" { Test-Rollback }

  "remove" {
    if (Get-Command krabb -ErrorAction SilentlyContinue) { krabb service uninstall --yes }
    $global:LASTEXITCODE = 0
  }

  default { throw "Unknown drill step '$Step'." }
}
