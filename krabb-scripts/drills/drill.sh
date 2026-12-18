#!/usr/bin/env bash
# Steps of the Install and Update drills on Linux and macOS. The serve steps also run on
# Windows, under Git Bash. Each step reads and extends the job environment through
# GITHUB_ENV and GITHUB_PATH, so the workflow lists them as named steps.
set -euo pipefail

REGISTRY="ghcr.io/$(printf '%s' "${GITHUB_REPOSITORY:-krabblab/krabb}" | tr '[:upper:]' '[:lower:]')/plugins"

usage() {
    printf '%s\n' 'Usage: krabb-scripts/drills/drill.sh STEP'
    printf '%s\n' 'Run one Install or Update drill step; see the case list for the steps.'
}

fail() {
    echo "::error::$*"
    [ -z "${KRABB_HOME:-}" ] || tail -n 40 "$KRABB_HOME"/logs/*.log 2>/dev/null || true
    exit 1
}

# GNU tools mark a line whose file name has a backslash, as Windows paths do, with one.
digest() {
    local sum
    sum=$(sha256sum "$1" 2>/dev/null || shasum -a 256 "$1")
    sum=${sum#\\}
    printf '%s\n' "${sum%% *}"
}

python() {
    if [ "$RUNNER_OS" = Windows ]; then command python "$@"; else python3 "$@"; fi
}

daemon_state() {
    krabb --json status < /dev/null | jq -r .daemon
}

until_daemon() {
    for _ in $(seq 1 60); do
        [ "$(daemon_state)" = "$1" ] && return 0
        sleep 1
    done

    return 1
}

wait_daemon() {
    until_daemon "$1" || fail "The daemon did not become $1."
}

has_session() {
    krabb --json session list < /dev/null | jq -e --arg id "$1" '.items[] | select(.id == $id)' \
        > /dev/null
}

# systemd reads user units from the runner's own home and needs a user session, so Linux
# keeps Krabb's home isolated but uses the runner's systemd user manager.
runner_systemd() {
    [ "$RUNNER_OS" = Linux ] || return 0
    XDG_RUNTIME_DIR="/run/user/$(id -u)"
    XDG_CONFIG_HOME="$KRABB_RUNNER_HOME/.config"
    export XDG_RUNTIME_DIR XDG_CONFIG_HOME
}

enable_systemd() {
    [ "$RUNNER_OS" = Linux ] || return 0
    sudo loginctl enable-linger "$(id -un)"
    runner_systemd

    for _ in $(seq 1 30); do
        state=$(systemctl --user is-system-running 2>/dev/null || true)
        [ "$state" = running ] || [ "$state" = degraded ] && break
        sleep 1
    done
}

# The name of Krabb's archive at VERSION in DIR, without its extension. Releases before 0.2
# publish it only under its old name.
core_name() {
    local dir=$1 version=$2

    if [ -f "$dir/krabb-v$version-$KRABB_TARGET.$KRABB_ARCHIVE" ]; then
        echo "krabb-v$version-$KRABB_TARGET"
    else
        echo "krabb-core-v$version-$KRABB_TARGET"
    fi
}

# The folder Krabb's ARCHIVE unpacks into. awk reads the whole listing, since head would close
# the pipe early and tar would fail writing to it.
core_folder() {
    tar -tzf "$1" | awk -F / 'NR == 1 { print $1 }'
}

# Checks that DIR holds the core archive at VERSION and its SHA256SUMS line.
check_release() {
    local dir=$1 version=$2
    local archive
    archive="$(core_name "$dir" "$version").$KRABB_ARCHIVE"

    test -f "$dir/$archive" || fail "The release in $dir has no $archive."
    test -f "$dir/SHA256SUMS" || fail "The release in $dir has no SHA256SUMS."

    awk -v archive="$archive" -v sum="$(digest "$dir/$archive")" \
        '$1 == sum && ($2 == archive || $2 == "*" archive) { found = 1 } END { exit !found }' \
        "$dir/SHA256SUMS" || fail "SHA256SUMS in $dir does not match $archive."
}

# Checks that DIR holds the installers a release attaches and their SHA256SUMS lines.
check_installers() {
    local dir=$1 name

    for name in install.sh install.ps1 uninstall.sh uninstall.ps1; do
        test -f "$dir/$name" || fail "The installers in $dir have no $name."

        awk -v name="$name" -v sum="$(digest "$dir/$name")" \
            '$1 == sum && $2 == name { found = 1 } END { exit !found }' "$dir/SHA256SUMS" ||
            fail "SHA256SUMS in $dir does not match $name."
    done
}

# Plugins come from an index of the plugin archives in DIR when it has any, with published
# versions filling in the rest, and from the published index otherwise.
serve_plugins() {
    local dir=$1 index plugins file built=false

    for file in "$dir"/krabb-plugin-*-v*-"$KRABB_TARGET.$KRABB_ARCHIVE"; do
        if [ -f "$file" ]; then built=true; fi
    done

    if [ "$built" = true ]; then
        index=$(python krabb-scripts/plugins.py local "$dir" "$KRABB_TARGET" \
            "$RUNNER_TEMP/plugins" "$REGISTRY")
        plugins=$(python krabb-scripts/plugins.py ids "$index")
        echo "KRABB_PLUGIN_INDEX=$index" >> "$GITHUB_ENV"
        echo "Plugins come from the local index $index."
    else
        plugins=$(python krabb-scripts/plugins.py ids "$REGISTRY")
        echo "Plugins come from the published index."
    fi

    echo "KRABB_PLUGINS=$plugins" >> "$GITHUB_ENV"
}

install_serve() {
    local version
    version=$(bash krabb-scripts/version.sh)
    check_release "$RUNNER_TEMP/release" "$version"
    check_installers "$RUNNER_TEMP/installers"
    serve_plugins "$RUNNER_TEMP/release"
    echo "KRABB_EXPECTED=$version" >> "$GITHUB_ENV"
}

install_home() {
    local user="$RUNNER_TEMP/user"
    mkdir -p "$user"

    {
        echo "KRABB_RUNNER_HOME=$HOME"
        echo "HOME=$user"
        echo "XDG_CONFIG_HOME=$user/.config"
        echo "KRABB_HOME=$user/.krabb"
        echo "KRABB_PREFIX=$user/.local"
        echo "KRABB_RELEASE_BASE=file://$RUNNER_TEMP/release"
    } >> "$GITHUB_ENV"

    echo "$user/.local/bin" >> "$GITHUB_PATH"
}

install_plugins() {
    local failed=() installed id

    for id in $(jq -r '.[]' <<<"$KRABB_PLUGINS"); do
        krabb plugin install "$id" --yes < /dev/null || failed+=("$id")
    done

    installed=$(krabb --json plugin list | jq -r '.items[].id')

    for id in $(jq -r '.[]' <<<"$KRABB_PLUGINS"); do
        grep -qx "$id" <<<"$installed" || failed+=("$id (not listed)")
    done

    [ "${#failed[@]}" -eq 0 ] || fail "Plugins that did not install: ${failed[*]}"
}

install_health() {
    local unhealthy
    krabb --json doctor < /dev/null > /dev/null

    unhealthy=$(krabb --json plugin list | jq -r '[.items[]
        | select(.health | IN("needs setup", "configured", "ready") | not)
        | "\(.id) (\(.health))"] | join(", ")')

    [ -z "$unhealthy" ] || fail "Plugins that are not healthy: $unhealthy"
}

# The published tools plugin can predate the host shell, so only this run's archive is checked.
install_shell() {
    local tools="$KRABB_HOME/plugins/tools/bin/krabb-plugin-tools" workspace result request
    local archives=("$RUNNER_TEMP"/release/krabb-plugin-tools-v*-"$KRABB_TARGET.$KRABB_ARCHIVE")

    if [ ! -f "${archives[0]}" ]; then
        echo "The tools plugin comes from the published index; the host shell check is skipped."
        return
    fi

    test -x "$tools" || fail "The tools plugin is not installed."
    workspace="$RUNNER_TEMP/shell"
    mkdir -p "$workspace"

    request='{"jsonrpc":"2.0","id":1,"method":"shell_run",'
    request+='"params":{"command":"pwd -P > marker","approve":true}}'

    # Ending with shutdown, as Krabb does, lets the command finish; closed input ends the plugin.
    result=$(printf '%s\n' "$request" '{"jsonrpc":"2.0","id":2,"method":"shutdown"}' |
        env -u KRABB_SANDBOX_RUNTIME -u KRABB_SANDBOX_IMAGE KRABB_ROOT="$workspace" \
            KRABB_SHELL=ask "$tools") || fail "The tools plugin failed."

    jq -se 'any(.[]; .id == 1 and .result.status == 0)' <<<"$result" > /dev/null ||
        fail "The host shell did not run: $result"

    [ "$(cat "$workspace/marker")" = "$(cd "$workspace" && pwd -P)" ] ||
        fail "The host shell did not run in the workspace."
}

install_daemon() {
    local log="$RUNNER_TEMP/daemon.log" pid

    krabb-daemon >> "$log" 2>&1 &
    pid=$!
    until_daemon running || { cat "$log"; fail "The daemon did not start."; }
    krabb --json session new install-flow < /dev/null > /dev/null

    kill "$pid"
    wait "$pid" || true
    until_daemon stopped || { cat "$log"; fail "The daemon did not stop."; }

    krabb-daemon >> "$log" 2>&1 &
    pid=$!
    until_daemon running || { cat "$log"; fail "The daemon did not start."; }
    has_session install-flow || fail "The session did not survive the restart."

    kill "$pid"
    wait "$pid" || true
}

install_service() {
    local path
    enable_systemd

    path=$(krabb --json service install | jq -r .path)
    test -f "$path"
    test "$(krabb --json service status | jq -r .status)" = installed

    krabb service start
    wait_daemon running
    krabb --json session new service-flow < /dev/null > /dev/null

    krabb service restart
    wait_daemon running
    has_session service-flow || fail "The session did not survive the service restart."

    krabb service stop
    wait_daemon stopped
    krabb service uninstall --yes
    test ! -e "$path"
}

# Installs Krabb for everyone and runs it as a system service under its own account, then
# uninstalls the service and checks the data stays.
install_system() {
    local bin=/usr/local/bin config logs owner state unit

    sudo install -m 0755 "$KRABB_PREFIX/bin/krabb" "$KRABB_PREFIX/bin/krabb-daemon" "$bin/"

    # A clean environment, as an administrator's sudo gives, so no per-user home leaks in.
    as_admin() {
        sudo env -i PATH="$bin:/usr/bin:/bin:/usr/sbin:/sbin" "$bin/krabb" "$@" < /dev/null
    }

    unit=$(as_admin --json service install --system | jq -r .path) ||
        fail "The system service did not install."

    as_admin --json init > /dev/null || fail "The system home was not created."
    as_admin service start > /dev/null || fail "The system service did not start."

    for _ in $(seq 1 60); do
        state=$(as_admin --json status | jq -r .daemon)
        [ "$state" = running ] && break
        sleep 1
    done

    [ "$state" = running ] || fail "The system daemon is $state, not running."
    [ "$(as_admin --json doctor | jq -r .mode)" = system ] || fail "Doctor did not report system mode."

    config=$(as_admin --json doctor | jq -r .folders.config.path)/config.toml

    if [ "$RUNNER_OS" = macOS ]; then
        owner=$(sudo stat -f %Su "$config")
    else
        owner=$(sudo stat -c %U "$config")
    fi

    [ "$owner" = "$(as_admin --json doctor | jq -r .account)" ] ||
        fail "The system config belongs to $owner, not the service account."

    logs=$(as_admin --json doctor | jq -r .folders.state.path)/logs

    if [ "$RUNNER_OS" = macOS ]; then
        owner=$(sudo stat -f %Su "$logs")
    else
        owner=$(sudo stat -c %U "$logs")
    fi

    [ "$owner" != root ] || fail "The system log folder belongs to root."

    as_admin service stop > /dev/null
    as_admin service uninstall --yes > /dev/null

    sudo test ! -e "$unit" || fail "Uninstall left $unit."
    sudo test -f "$config" || fail "Uninstall removed the system config."

    # The later uninstall drill checks the per-user install, which these must not shadow.
    sudo rm -f "$bin/krabb" "$bin/krabb-daemon"
}

# Makes a home in the one-folder layout from before 0.1.0-rc.7 and checks the first command
# moves it into the OS folders.
install_layout() {
    local base="$RUNNER_TEMP/layout" legacy data

    legacy="$base/.config/krabb"

    env HOME="$base" XDG_CONFIG_HOME= KRABB_HOME="$legacy" krabb --json init < /dev/null > /dev/null ||
        fail "The one-folder home was not created."

    data=$(env -u KRABB_HOME HOME="$base" XDG_CONFIG_HOME= krabb --json doctor < /dev/null |
        jq -r .folders.data.path) || fail "Doctor failed after the move."

    [ "$data" != "$legacy" ] || fail "The first command left the home in $legacy."
    [ -f "$data/migrated.json" ] || fail "The moved home has no record of the move."
}

# Whether AG-UI still holds its saved token: setup without the token in the environment
# keeps the saved one, and fails when there is none.
token_kept() {
    krabb --json plugin setup ag-ui --from-env --no-activate < /dev/null |
        jq -e 'any(.changes[]; .name == "KRABB_AG_UI_TOKEN" and .change == "kept")' > /dev/null
}

# Backs up a home holding configuration, a credential, plugin state, and a session, wipes
# the installation with its folders, installs again, and restores the backup onto it.
install_backup() {
    local backup="$RUNNER_TEMP/backup" log="$RUNNER_TEMP/backup-daemon.log" pid result
    export KRABB_BACKUP_PASSPHRASE=drill-passphrase

    # A runner has no unlocked keyring, so the credential key lives in a file the wipe removes.
    export KRABB_KEYRING=0

    krabb --json config set backups.keep=3 < /dev/null > /dev/null
    krabb memory remember drill "The backup drill keeps this." < /dev/null > /dev/null

    # AG-UI's token needs no connection test, so setup reaches no outside service.
    KRABB_AG_UI_TOKEN=backup-drill-token-of-thirty-two-plus \
        krabb --json plugin setup ag-ui --from-env --no-activate < /dev/null > /dev/null ||
        fail "Setup did not save the credential."

    token_kept || fail "The credential was not saved."

    # A running daemon makes the backup itself, as it does for people who never stop it.
    krabb-daemon >> "$log" 2>&1 &
    pid=$!
    until_daemon running || { cat "$log"; fail "The daemon did not start."; }
    krabb --json session new backup-drill < /dev/null > /dev/null

    krabb --json backup create --to "$backup" --include-secrets < /dev/null > /dev/null ||
        fail "The backup failed."

    kill "$pid"
    wait "$pid" || true
    until_daemon stopped || { cat "$log"; fail "The daemon did not stop."; }

    sh "$RUNNER_TEMP/installers/uninstall.sh" --purge --yes
    [ ! -e "$KRABB_HOME" ] || fail "Purge left $KRABB_HOME."

    sh "$RUNNER_TEMP/installers/install.sh"

    result=$(krabb --json backup restore "$backup" --yes < /dev/null) || fail "The restore failed."
    echo "$result"

    jq -e '.sealed == true and (.missing | length == 0)' <<<"$result" > /dev/null ||
        fail "The restore did not bring back the credentials and every plugin."

    krabb --json doctor < /dev/null > /dev/null || fail "Doctor failed after the restore."

    [ "$(krabb --json config get backups.keep < /dev/null)" = 3 ] ||
        fail "The configuration did not come back."

    krabb memory show drill < /dev/null | grep -q "The backup drill keeps this." ||
        fail "The memory plugin's state did not come back."

    token_kept || fail "The sealed credential did not come back."

    krabb-daemon >> "$log" 2>&1 &
    pid=$!
    until_daemon running || { cat "$log"; fail "The restored daemon did not start."; }
    has_session backup-drill || fail "The session did not come back."

    kill "$pid"
    wait "$pid" || true
}

install_uninstall() {
    local path left
    runner_systemd

    krabb --json service install > /dev/null
    krabb service start
    sh "$RUNNER_TEMP/installers/uninstall.sh"

    if [ "$RUNNER_OS" = Linux ] && systemctl --user is-active --quiet krabb.service; then
        fail "Uninstall left the service running."
    fi

    for path in "$KRABB_PREFIX/bin/krabb" "$KRABB_PREFIX/bin/krabb-daemon"; do
        [ ! -e "$path" ] || fail "Uninstall left $path."
    done

    test -f "$KRABB_HOME/config.toml"
    test -d "$KRABB_HOME/plugins"
    sh "$RUNNER_TEMP/installers/uninstall.sh" --purge --yes

    left=$(find "$HOME" "$KRABB_RUNNER_HOME/.config/systemd" -iname '*krabb*' 2>/dev/null || true)
    [ -z "$left" ] || fail "Purge left: $left"
}

update_serve() {
    local candidate root unstable=false target
    candidate=$(bash krabb-scripts/version.sh)
    test "$candidate" != "$KRABB_PREVIOUS"
    check_release "$RUNNER_TEMP/previous" "$KRABB_PREVIOUS"
    check_release "$RUNNER_TEMP/candidate" "$candidate"
    check_installers "$RUNNER_TEMP/installers"

    # The previous release starts with the plugins people have with it: the published ones it
    # can load, never the candidate's, which may need a newer plugin protocol.
    echo "KRABB_PLUGINS=$(python krabb-scripts/plugins.py ids "$REGISTRY")" >> "$GITHUB_ENV"

    # `krabb update` reads a file:// base as a native path, so Windows uses D:/a/... form.
    root=${RUNNER_TEMP//\\//}

    case "$candidate" in *-*) unstable=true ;; esac

    # A stable Krabb refuses a named release candidate; it reaches one by following the
    # unstable channel, which takes the version the release base serves.
    target=$candidate

    case "$unstable:$KRABB_PREVIOUS" in
        true:*-*) ;;
        true:*) target=--unstable ;;
    esac

    {
        echo "KRABB_CANDIDATE=$candidate"
        echo "KRABB_REQUESTED=$target"
        echo "KRABB_UNSTABLE=$unstable"
        echo "KRABB_PREVIOUS_BASE=file://$root/previous"
        echo "KRABB_CANDIDATE_BASE=file://$root/candidate"
        echo "KRABB_BROKEN_BASE=file://$root/broken"
    } >> "$GITHUB_ENV"
}

update_broken() {
    local work broken="$RUNNER_TEMP/broken" release version name folder variable
    work=$(mktemp -d)
    mkdir -p "$broken"

    for release in previous candidate; do
        version=$KRABB_PREVIOUS
        [ "$release" = candidate ] && version=$KRABB_CANDIDATE
        name=$(core_name "$RUNNER_TEMP/$release" "$version")
        folder=$(core_folder "$RUNNER_TEMP/$release/$name.tar.gz")
        mkdir -p "$work/$release"
        tar -xzf "$RUNNER_TEMP/$release/$name.tar.gz" -C "$work/$release"
        variable=KRABB_PREVIOUS_DAEMON
        [ "$release" = candidate ] && variable=KRABB_CANDIDATE_DAEMON
        echo "$variable=$(digest "$work/$release/$folder/bin/krabb-daemon")" >> "$GITHUB_ENV"
    done

    # The broken release serves both names, so a Krabb that reads either one finds it.
    cp /usr/bin/false "$work/candidate/$folder/bin/krabb-daemon"
    : > "$broken/SHA256SUMS"

    for name in "krabb-v$KRABB_CANDIDATE-$KRABB_TARGET" \
        "krabb-core-v$KRABB_CANDIDATE-$KRABB_TARGET"; do
        COPYFILE_DISABLE=1 tar -czf "$broken/$name.tar.gz" -C "$work/candidate" "$folder"
        printf '%s  %s\n' "$(digest "$broken/$name.tar.gz")" "$name.tar.gz" >> "$broken/SHA256SUMS"
    done
}

# The home sits where every Krabb before 0.1.0-rc.7 kept it, as one folder, so the update
# has to move it and the rollback has to move it back.
update_home() {
    local user="$RUNNER_TEMP/user" config
    mkdir -p "$user"

    {
        echo "KRABB_RUNNER_HOME=$HOME"
        echo "HOME=$user"
        echo "KRABB_PREFIX=$user/.local"
    } >> "$GITHUB_ENV"

    echo "$user/.local/bin" >> "$GITHUB_PATH"

    if [ "$RUNNER_OS" = Linux ]; then
        KRABB_RUNNER_HOME=$HOME enable_systemd
        config=$XDG_CONFIG_HOME
        echo "XDG_RUNTIME_DIR=$XDG_RUNTIME_DIR" >> "$GITHUB_ENV"
    else
        config="$user/.config"
    fi

    echo "XDG_CONFIG_HOME=$config" >> "$GITHUB_ENV"
    echo "KRABB_HOME=$config/krabb" >> "$GITHUB_ENV"
}

update_previous() {
    KRABB_RELEASE_BASE="$KRABB_PREVIOUS_BASE" sh "$RUNNER_TEMP/installers/install.sh"
    test "$(krabb --json version | jq -r .version)" = "$KRABB_PREVIOUS"
}

update_setup() {
    local flags=(--yes) id
    krabb --json init < /dev/null > /dev/null
    [ "$KRABB_UNSTABLE" = true ] && flags+=(--unstable)

    for id in $(jq -r '.[]' <<<"$KRABB_PLUGINS"); do
        krabb plugin install "$id" "${flags[@]}" < /dev/null
    done

    krabb --json service install > /dev/null
    krabb service start
    wait_daemon running
    krabb --json session new update-drill < /dev/null > /dev/null
    krabb --json plugin list < /dev/null | jq -c '[.items[].id] | sort' > "$RUNNER_TEMP/plugins.ids"
    cat "$KRABB_HOME/config.toml" "$KRABB_HOME/plugins.lock" > "$RUNNER_TEMP/state"
}

update_restore() {
    local err="$RUNNER_TEMP/failed.err" status plugins

    if KRABB_RELEASE_BASE="$KRABB_BROKEN_BASE" \
        krabb --json update "$KRABB_REQUESTED" --yes < /dev/null > /dev/null 2> "$err"; then
        cat "$err"
        fail "The update succeeded although the new daemon cannot start."
    fi

    cat "$err"
    grep -q "so Krabb $KRABB_PREVIOUS was restored" "$err" || fail "The update did not restore."
    test "$(krabb --json version | jq -r .version)" = "$KRABB_PREVIOUS" || fail "The CLI was not restored."

    [ "$(digest "$KRABB_PREFIX/bin/krabb-daemon")" = "$KRABB_PREVIOUS_DAEMON" ] ||
        fail "The daemon binary was not restored."

    until_daemon running || fail "The service did not return."
    status=$(krabb --json status < /dev/null)
    jq -e '.recovery == null' <<<"$status" > /dev/null || fail "The recovery point remains."

    cat "$KRABB_HOME/config.toml" "$KRABB_HOME/plugins.lock" | cmp -s - "$RUNNER_TEMP/state" ||
        fail "The configuration or plugin lock was not restored."

    plugins=$(krabb --json plugin list < /dev/null | jq -c '[.items[].id] | sort')
    [ "$plugins" = "$(cat "$RUNNER_TEMP/plugins.ids")" ] || fail "The plugins changed: $plugins."
    has_session update-drill || fail "The session did not survive the restore."
}

ready() {
    krabb --json status < /dev/null |
        jq -c '[.plugin_states[] | select(.state == "ready") | .id]'
}

update_candidate() {
    local before after detached result status
    before=$(ready)

    detached=$(krabb --json plugin list < /dev/null | jq -r --argjson ready "$before" '
        [.items[] | select(.id as $id | $ready | index($id))
          | select(.capabilities | all(. == "client") | not) | .id][0] // empty')

    [ -n "$detached" ] || fail "No plugin is loaded, so none can stay detached."
    krabb --json plugin detach "$detached" < /dev/null > /dev/null
    echo "Detached $detached; ready before the update: $before."

    result=$(KRABB_RELEASE_BASE="$KRABB_CANDIDATE_BASE" \
        krabb --json update "$KRABB_REQUESTED" --yes < /dev/null) || fail "The update failed."

    echo "$result"

    jq -e --arg version "$KRABB_CANDIDATE" \
        '.status == "updated" and .version == $version and ((.unloaded // []) | length == 0)' \
        <<<"$result" > /dev/null || fail "The update result is not a clean update."

    test "$(krabb --json version | jq -r .version)" = "$KRABB_CANDIDATE" || fail "The CLI was not replaced."

    [ "$(digest "$KRABB_PREFIX/bin/krabb-daemon")" = "$KRABB_CANDIDATE_DAEMON" ] ||
        fail "The daemon binary was not replaced."

    status=$(krabb --json status < /dev/null)
    jq -e '.daemon == "running"' <<<"$status" > /dev/null || fail "The service is not running."

    jq -e --arg from "$KRABB_PREVIOUS" '.recovery.accepted == true and .recovery.from == $from' \
        <<<"$status" > /dev/null || fail "The recovery point was not kept."

    after=$(ready)
    echo "Ready after the update: $after."

    jq -e --arg id "$detached" --argjson after "$after" \
        'map(select(. != $id)) - $after | length == 0' <<<"$before" > /dev/null ||
        fail "Plugins loaded before the update are not loaded after it."

    jq -e --arg id "$detached" 'index($id) == null' <<<"$after" > /dev/null ||
        fail "The detached plugin $detached was attached by the update."

    has_session update-drill || fail "The session did not survive the update."

    [ -f "$KRABB_HOME/moved.json" ] || fail "The update did not move the one-folder home."

    [ "$(krabb --json doctor < /dev/null | jq -r .folders.data.path)" != "$KRABB_HOME" ] ||
        fail "The updated Krabb still keeps its data in $KRABB_HOME."

    krabb --json plugin attach "$detached" < /dev/null > /dev/null
    ready | jq -e --arg id "$detached" 'index($id) != null' > /dev/null ||
        fail "The detached plugin $detached did not attach again."
}

update_rollback() {
    local daemon="$KRABB_PREFIX/bin/krabb-daemon" rollback result

    krabb service stop
    wait_daemon stopped
    cp /usr/bin/false "$daemon.broken"
    mv -f "$daemon.broken" "$daemon"
    krabb service start || true
    sleep 15

    [ "$(daemon_state)" = stopped ] || fail "The daemon started although it cannot."

    rollback="$KRABB_HOME/updates/recovery/bin/0/krabb"
    test -x "$rollback" || fail "The recovery point has no krabb binary."
    result=$("$rollback" --json update --rollback --yes < /dev/null) || fail "Rollback failed."
    echo "$result"

    jq -e --arg version "$KRABB_PREVIOUS" '.status == "restored" and .version == $version' \
        <<<"$result" > /dev/null || fail "The rollback result is not a restore."

    test "$(krabb --json version | jq -r .version)" = "$KRABB_PREVIOUS" || fail "The CLI was not restored."
    [ "$(digest "$daemon")" = "$KRABB_PREVIOUS_DAEMON" ] || fail "The daemon was not restored."
    wait_daemon running
    has_session update-drill || fail "The session did not survive the rollback."

    krabb --json status < /dev/null | jq -e '.recovery == null' > /dev/null ||
        fail "The recovery point remains after the rollback."

    [ ! -e "$KRABB_HOME/moved.json" ] || fail "The rollback left the home in its new folders."
}

# Runs the unattended provisioning guide's script in a fresh home of its own, with a fixture
# Telegram token and the credential key in a file, since a runner has no unlocked keyring,
# so a step that would ask a question, or lose its JSON, fails the drill.
install_provision() {
    local home="$RUNNER_TEMP/provision" health

    env KRABB_HOME="$home" KRABB_KEYRING=0 KRABB_PROVISION_INSTALL=0 KRABB_PROVISION_SERVICE=0 \
        KRABB_PLUGINS=telegram KRABB_OWNER_TELEGRAM=123456789 \
        KRABB_TELEGRAM_TOKEN=123456:fixture-token \
        bash krabb-scripts/provision.sh || fail "The provisioning script did not finish."

    health=$(KRABB_HOME="$home" KRABB_KEYRING=0 krabb --json plugin list < /dev/null |
        jq -r '.items[] | select(.id == "telegram") | .health')

    [ "$health" = configured ] || fail "Provisioning left Telegram $health, not configured."

    grep -q '^owner = "123456789"' "$home/config.toml" ||
        fail "Provisioning did not save the Telegram owner."

    grep -q '^preset = "standard"' "$home/config.toml" ||
        fail "Provisioning did not save the preset."
}

main() {
    case "${1:-}" in
        install-serve) install_serve ;;
        install-home) install_home ;;
        install) sh "$RUNNER_TEMP/installers/install.sh" ;;
        version) test "$(krabb --json version | jq -r .version)" = "$KRABB_EXPECTED" ;;
        init) krabb --json init < /dev/null ;;
        doctor) krabb --json doctor < /dev/null ;;
        status) krabb --json status < /dev/null ;;
        plugins) install_plugins ;;
        health) install_health ;;
        shell) install_shell ;;
        daemon) install_daemon ;;
        service) install_service ;;
        system) install_system ;;
        layout) install_layout ;;
        backup) install_backup ;;
        uninstall) install_uninstall ;;
        provision) install_provision ;;
        update-serve) update_serve ;;
        broken) update_broken ;;
        update-home) update_home ;;
        previous) update_previous ;;
        setup) update_setup ;;
        restore) update_restore ;;
        update) update_candidate ;;
        rollback) update_rollback ;;
        remove) { command -v krabb > /dev/null && krabb service uninstall --yes; } || true ;;

        *)
            usage >&2
            exit 2
            ;;
    esac
}

main "$@"
