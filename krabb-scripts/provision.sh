#!/usr/bin/env bash
# Provisions Krabb from start to finish without a person: install, home, security preset,
# intelligence provider and plugins with their secrets from the environment, the service, and
# health checks. Every step reads no terminal input, so a step that would ask a question fails
# instead.
#
# Settings, all optional unless a step needs them:
#   KRABB_PROVISION_INSTALL=0   skip the install, when `krabb` is already on PATH
#   KRABB_PRESET                security preset to save, default `standard`
#   KRABB_PROVIDER              intelligence plugin to install and select, such as `openai`
#   KRABB_PLUGINS               space-separated plugins to install, such as `telegram tools`
#   KRABB_OWNER_<CHANNEL>       sender ID that owns a channel, such as KRABB_OWNER_TELEGRAM;
#                               without it the channel stays closed and answers nobody
#   KRABB_PROVISION_SERVICE=0   skip installing and starting the service
# Each plugin's own variables, such as KRABB_TELEGRAM_TOKEN, are read by its setup. Needs curl
# for the install and jq to read Krabb's JSON.
set -euo pipefail

# No step may wait for an answer.
exec < /dev/null

step() {
    printf '%s\n' "==> $*" >&2
}

fail() {
    printf '%s\n' "Step failed: krabb $*" >&2
    exit 1
}

# Quotes VALUE as a TOML string, so a quote in it cannot change the setting saved.
toml() {
    jq -Rn --arg value "$1" '$value'
}

# Runs one Krabb command with JSON output, so its result and exit code are stable.
krabb_json() {
    krabb --json "$@" > /dev/null || fail "$@"
}

# Installs plugin ID, then saves its secrets and settings from the environment when it has any.
plugin() {
    local id=$1 owner list report

    step "Install the $id plugin"
    krabb_json plugin install "$id" --yes

    owner="KRABB_OWNER_$(printf '%s' "$id" | tr '[:lower:]-' '[:upper:]_')"

    if [ -n "${!owner:-}" ]; then
        krabb_json config set "channels.$id.owner=$(toml "${!owner}")"
    fi

    # Captured first, so a failing list stops the script instead of reading as "no setup".
    # Health is no guide here: an exported secret already counts as set up, but is not saved.
    list=$(krabb --json plugin list) || fail plugin list

    if jq -e --arg id "$id" '.items[] | select(.id == $id and .setup_command != null)' \
        <<< "$list" > /dev/null; then
        step "Set up the $id plugin from the environment"
        report=$(krabb --json "$id" setup --from-env --no-activate) || fail "$id" setup

        if jq -e '.check.status == "failed"' <<< "$report" > /dev/null; then
            printf '%s\n' "Warning: the $id connection check failed; check its variables." >&2
        fi

        if jq -e '.opening != null' <<< "$report" > /dev/null; then
            printf '%s\n' "Warning: the $id channel answers nobody; set $owner to your ID." >&2
        fi
    fi
}

if [ "${KRABB_PROVISION_INSTALL:-1}" != 0 ]; then
    step "Install Krabb"
    bin="${KRABB_PREFIX:-$HOME/.local}/bin"

    # The installer refuses an existing Krabb, which only `krabb update` changes, so a second
    # run provisions the installed one.
    if [ -e "$bin/krabb" ]; then
        printf '%s\n' "Krabb is already installed in $bin; update it with \`krabb update\`."
    else
        curl -fsSL https://github.com/krabblab/krabb/releases/latest/download/install.sh | sh
    fi

    # The installer only suggests adding its folder to PATH, so this shell adds it itself.
    PATH="$bin:$PATH"
fi

step "Create the home"
krabb_json init

step "Save the ${KRABB_PRESET:-standard} security preset"
krabb_json config set "preset=$(toml "${KRABB_PRESET:-standard}")"

if [ -n "${KRABB_PROVIDER:-}" ]; then
    plugin "$KRABB_PROVIDER"

    step "Select $KRABB_PROVIDER as the intelligence provider"
    krabb_json config set "provider=$(toml "$KRABB_PROVIDER")"
fi

for id in ${KRABB_PLUGINS:-}; do
    plugin "$id"
done

if [ "${KRABB_PROVISION_SERVICE:-1}" != 0 ]; then
    step "Install and start the service"
    krabb_json service install
    krabb_json service start
fi

step "Check health"
krabb_json doctor
krabb_json status
