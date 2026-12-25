# Provisions Krabb from start to finish without a person: install, home, security preset,
# intelligence provider and plugins with their secrets from the environment, the service, and
# health checks. Every step reads no terminal input, so a step that would ask a question fails
# instead. The Windows counterpart of provision.sh.
#
# Settings, all optional unless a step needs them:
#   KRABB_PROVISION_INSTALL=0   skip the install, when `krabb` is already on PATH
#   KRABB_PRESET                security preset to save, default `standard`
#   KRABB_PROVIDER              intelligence plugin to install and select, such as `openai`
#   KRABB_PLUGINS               space-separated plugins to install, such as `telegram tools`
#   KRABB_OWNER_<CHANNEL>       sender ID that owns a channel, such as KRABB_OWNER_TELEGRAM
#   KRABB_PROVISION_SERVICE=0   skip installing and starting the service
#   KRABB_PREFIX                where the installer put Krabb, as for install.ps1
# Each plugin's own variables, such as KRABB_TELEGRAM_TOKEN, are read by its setup.

$ErrorActionPreference = "Stop"

function Write-Step([string] $Message) {
    [Console]::Error.WriteLine("==> $Message")
}

function Stop-Provision([string] $Command) {
    [Console]::Error.WriteLine("Step failed: krabb $Command")
    exit 1
}

# Quotes VALUE as a TOML string, so a quote in it cannot change the setting saved; JSON's
# escapes are TOML's too.
function ConvertTo-Toml([string] $Value) {
    return ConvertTo-Json -Compress $Value
}

# Runs one Krabb command with JSON output and no input, so its result and exit code are stable
# and no step can wait for an answer.
function Invoke-Krabb {
    $output = $null | & krabb --json @args
    if ($LASTEXITCODE -ne 0) { Stop-Provision "$args" }
    return $output
}

# Installs plugin ID, then saves its secrets and settings from the environment when it has any.
function Install-Plugin([string] $Id) {
    Write-Step "Install the $Id plugin"
    Invoke-Krabb plugin install $Id --yes | Out-Null

    $name = "KRABB_OWNER_" + $Id.ToUpperInvariant().Replace("-", "_")
    $owner = [Environment]::GetEnvironmentVariable($name)

    if ($owner) {
        Invoke-Krabb config set "channels.$Id.owner=$(ConvertTo-Toml $owner)" | Out-Null
    }

    # Health is no guide here: an exported secret already counts as set up, but is not saved.
    $list = Invoke-Krabb plugin list | Out-String | ConvertFrom-Json
    $plugin = $list.items | Where-Object { $_.id -eq $Id -and $null -ne $_.setup_command }

    if ($plugin) {
        Write-Step "Set up the $Id plugin from the environment"
        $report = Invoke-Krabb $Id setup --from-env --no-activate | Out-String | ConvertFrom-Json

        if ($report.check.status -eq "failed") {
            $warning = "Warning: the $Id connection check failed; check its variables."
            [Console]::Error.WriteLine($warning)
        }

        if ($report.opening) {
            $warning = "Warning: the $Id channel answers nobody; set $name to your ID."
            [Console]::Error.WriteLine($warning)
        }
    }
}

if ($env:KRABB_PROVISION_INSTALL -ne "0") {
    Write-Step "Install Krabb"

    $bin = if ($env:KRABB_PREFIX) {
        Join-Path $env:KRABB_PREFIX "bin"
    } else {
        Join-Path $env:LOCALAPPDATA "Krabb\bin"
    }

    # The installer refuses an existing Krabb, which only `krabb update` changes, so a second
    # run provisions the installed one.
    if (Test-Path -LiteralPath (Join-Path $bin "krabb.exe") -PathType Leaf) {
        Write-Output "Krabb is already installed in $bin; update it with ``krabb update``."
    } else {
        $installer = "https://github.com/krabblab/krabb/releases/latest/download/install.ps1"
        Invoke-RestMethod $installer | Invoke-Expression
    }

    # The installer adds its folder to the PATH of new terminals, so this one adds it itself.
    if (($env:Path -split ";") -notcontains $bin) { $env:Path = "$bin;$env:Path" }
}

$preset = if ($env:KRABB_PRESET) { $env:KRABB_PRESET } else { "standard" }

Write-Step "Create the home"
Invoke-Krabb init | Out-Null

Write-Step "Save the $preset security preset"
Invoke-Krabb config set "preset=$(ConvertTo-Toml $preset)" | Out-Null

if ($env:KRABB_PROVIDER) {
    Install-Plugin $env:KRABB_PROVIDER

    Write-Step "Select $($env:KRABB_PROVIDER) as the intelligence provider"
    Invoke-Krabb config set "provider=$(ConvertTo-Toml $env:KRABB_PROVIDER)" | Out-Null
}

foreach ($id in ($env:KRABB_PLUGINS -split "\s+" | Where-Object { $_ })) {
    Install-Plugin $id
}

if ($env:KRABB_PROVISION_SERVICE -ne "0") {
    Write-Step "Install and start the service"
    Invoke-Krabb service install | Out-Null
    Invoke-Krabb service start | Out-Null
}

Write-Step "Check health"
Invoke-Krabb doctor | Out-Null
Invoke-Krabb status | Out-Null
