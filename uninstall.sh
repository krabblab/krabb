#!/bin/sh
set -eu

usage() {
    printf '%s\n' \
        'Usage: uninstall.sh [--purge] [--yes]' \
        'Remove Krabb software: its service and the krabb and krabb-daemon binaries.' \
        'KRABB_HOME stays with plugins, settings, credentials, and conversations.' \
        '--purge  Also remove KRABB_HOME, its keyring entry, and the stores Krabb created.' \
        '--yes    Skip the confirmation that --purge asks for.' \
        'Environment: KRABB_PREFIX, and KRABB_HOME when no service is installed.'
}

die() {
    printf '[ERROR] %s\n' "$*" >&2
    exit 2
}

info() {
    printf '[INFO] %s\n' "$*"
}

# Starts a group of output lines, with one blank line before it once anything was printed.
section() {
    [ "$spaced" = false ] || printf '\n'
    spaced=true
}

spaced=false

purge=false
yes=false

for argument in "$@"; do
    case "$argument" in
        --purge) purge=true ;;
        --yes | -y) yes=true ;;

        --help | -h)
            usage
            exit 0
            ;;

        *)
            usage >&2
            exit 2
            ;;
    esac
done

[ -n "${HOME:-}" ] || die 'HOME is not set; configure KRABB_PREFIX and KRABB_HOME.'

prefix=${KRABB_PREFIX:-"$HOME/.local"}
daemon="$prefix/bin/krabb-daemon"
label=it.airscript.krabb
system=$(uname -s)

case "$system" in
    Linux) service="${XDG_CONFIG_HOME:-"$HOME/.config"}/systemd/user/krabb.service" ;;
    Darwin) service="$HOME/Library/LaunchAgents/$label.plist" ;;
    *) die 'Unsupported operating system; use uninstall.ps1 on Windows.' ;;
esac

removed=''
kept=''

note() {
    eval "$1=\"\$$1
  \$2\""
}

# The program a service definition runs, as `krabb service install` writes it.
program() {
    case "$system" in
        Linux)
            sed -n 's/^ExecStart="\(.*\)"$/\1/p' "$service" | head -n 1 |
                sed -e 's/\\"/"/g' -e 's/\\\\/\\/g'
            ;;

        Darwin)
            tr -d '\n' < "$service" |
                sed -n 's:.*<key>ProgramArguments</key><array><string>\([^<]*\)</string>.*:\1:p' |
                sed -e 's/&lt;/</g' -e 's/&gt;/>/g' -e 's/&quot;/"/g' -e "s/&apos;/'/g" \
                    -e 's/&amp;/\&/g'
            ;;
    esac
}

# A variable the installed service sets, decoded from the definition.
setting() {
    case "$system" in
        Linux)
            sed -n "s/^Environment=\"$1=\\(.*\\)\"\$/\\1/p" "$service" | head -n 1 |
                sed -e 's/%%/%/g' -e 's/\\\$/$/g' -e 's/\\"/"/g' -e 's/\\\\/\\/g'
            ;;

        Darwin)
            tr -d '\n' < "$service" |
                sed -n "s:.*<key>$1</key><string>\\([^<]*\\)</string>.*:\\1:p" |
                sed -e 's/&lt;/</g' -e 's/&gt;/>/g' -e 's/&quot;/"/g' -e "s/&apos;/'/g" \
                    -e 's/&amp;/\&/g'
            ;;
    esac
}

# Only a service that runs this installation's daemon belongs to this installation; another
# Krabb, such as a build installed elsewhere, keeps its service.
owned=false

if [ -f "$service" ]; then
    runs=$(program)

    if [ -n "$runs" ] && { [ "$runs" = "$daemon" ] || [ "$runs" -ef "$daemon" ]; }; then
        owned=true
    else
        note kept "$service, the service of the Krabb at ${runs:-an unknown location}"
    fi
fi

# The installed service names the home and stores this installation really uses. They are
# read now, because the definition is removed before the stores are.
variables='KRABB_HOME KRABB_DB KRABB_MEMORY KRABB_CREDENTIALS KRABB_CREDENTIALS_KEY KRABB_TIMER
KRABB_ROOT KRABB_MEDIA KRABB_CODEX_HOME KRABB_CONFIG_DIR KRABB_DATA_DIR KRABB_STATE_DIR
KRABB_CACHE_DIR KRABB_RUNTIME_DIR'

for variable in $variables; do
    value=''
    [ "$owned" = false ] || value=$(setting "$variable")
    eval "defined_$variable=\$value"
done

path() {
    eval "value=\${defined_$1:-}"
    [ -n "$value" ] || eval "value=\${$1:-}"
    printf '%s' "$value"
}

home=$(path KRABB_HOME)

# A home moved to the standard folders leaves a marker in its old folder that sends KRABB_HOME
# on, as Krabb itself follows it, so an older service or profile still finds the real home.
forwarded=''

if [ -n "$home" ] && [ -f "$home/moved.json" ] &&
    { [ -f "$home/moved.settled" ] || [ -f "$home/updates/recovery/point.json" ]; }; then
    forwarded=$home
    home=''
fi

# The XDG specification says relative values are invalid and must be ignored.
xdg() {
    eval "value=\${$1:-}"

    case "$value" in
        /*) printf '%s' "$value" ;;
        *) printf '%s' "$HOME/$2" ;;
    esac
}

# The standard folders of each kind, which Krabb names after itself, as it lays them out.
case "$system" in
    Darwin)
        standard_config="$HOME/Library/Application Support/Krabb"
        standard_data=$standard_config
        standard_state="$HOME/Library/Logs/Krabb"
        standard_cache="$HOME/Library/Caches/Krabb"
        standard_runtime="$standard_data/run"
        ;;

    *)
        standard_config="$(xdg XDG_CONFIG_HOME .config)/krabb"
        standard_data="$(xdg XDG_DATA_HOME .local/share)/krabb"
        standard_state="$(xdg XDG_STATE_HOME .local/state)/krabb"
        standard_cache="$(xdg XDG_CACHE_HOME .cache)/krabb"
        standard_runtime="$standard_state/run"
        ;;
esac

# Deleting a folder that is not a Krabb home, such as HOME itself, would destroy user files.
marked() {
    for marker in plugins.lock config.toml schema.json moved.json; do
        [ ! -f "$1/$marker" ] || return 0
    done

    return 1
}

# The home folders Krabb may delete, one per line, leaving out those inside one already listed.
folders=''

add() {
    [ -e "$1" ] || return 0

    while IFS= read -r folder; do
        [ -n "$folder" ] || continue

        case "$1" in "$folder" | "$folder"/*) return 0 ;; esac
    done << FOLDERS
$folders
FOLDERS

    folders=${folders:+"$folders
"}$1
}

# Each kind lives where its variable says, else in KRABB_HOME, else in its standard folder, as
# Krabb resolves it. A variable that moves a kind elsewhere names a folder that may hold anything.
moved=''
krabb_home=false
[ -z "$home" ] || ! marked "$home" || krabb_home=true

for kind in data config state cache runtime; do
    variable="KRABB_$(printf '%s' "$kind" | tr '[:lower:]' '[:upper:]')_DIR"
    eval "standard=\$standard_$kind"
    value=$(path "$variable")

    # A one-folder home keeps its cache and runtime files in folders of their own inside it.
    if [ -z "$value" ] && [ -n "$home" ]; then
        case "$kind" in
            cache) value="$home/cache" ;;
            runtime) value="$home/run" ;;
            *) value=$home ;;
        esac
    fi

    value=${value:-$standard}
    inside=false

    if [ -n "$home" ]; then
        case "$value" in
            "$home") inside=$krabb_home ;;

            # What follows the home must stay below it: a `..` there climbs out again, so the
            # path only starts like the home and may end anywhere.
            "$home"/*)
                case "${value#"$home"}" in
                    */../* | */..) ;;
                    *) inside=$krabb_home ;;
                esac
                ;;
        esac
    fi

    # A cache that is the home itself is no cache: emptying it would take the data along.
    # Compared as folders, since `home//` and `home/.` are the home under another spelling.
    if [ "$kind" = cache ] && [ -n "$home" ] && [ "$value" -ef "$home" ]; then
        inside=false
    fi

    if [ "$value" = "$standard" ] || [ "$inside" = true ]; then
        add "$value"
        eval "own_$kind=true"
    else
        [ -z "$(path "$variable")" ] || moved="$moved $variable"
        eval "own_$kind=false"
    fi

    eval "folder_$kind=\$value"
done

# Without KRABB_HOME the standard folders belong to this person's default home, even those a
# variable moved a kind away from. With it they may hold another home, so they stay.
if [ -z "$home" ]; then
    for kind in data config state cache runtime; do
        eval "add \"\$standard_$kind\""
    done
fi

# An earlier home may still sit in the one-folder place Krabb used before the standard folders.
older="$(xdg XDG_CONFIG_HOME .config)/krabb"

for folder in "$older" "$forwarded"; do
    [ -z "$folder" ] || [ -n "$home" ] || ! marked "$folder" || add "$folder"
done

# A move that is not finished yet keeps a full copy of the home in its old folder, which the
# record in the new data folder names.
record="$folder_data/migrated.json"

if [ "$own_data" = true ] && [ -f "$record" ]; then
    from=$(sed -n 's/^[[:space:]]*"from"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' "$record" |
        head -n 1)

    [ -z "$from" ] || ! marked "$from" || add "$from"
fi

if [ -n "$home" ] && [ -e "$home" ] && [ "$krabb_home" = false ]; then
    note kept "$home, because it does not look like a Krabb home"
fi

if [ "$purge" = true ] && [ "$yes" = false ]; then
    # Piped from curl, standard input is the script, so the answer comes from the terminal.
    ( : < /dev/tty ) 2>/dev/null || die 'Confirm --purge with --yes when no terminal is available.'

    printf '%s\n' 'Purging deletes the Krabb home with its plugins, settings, credentials, and' \
        'conversations, its keyring entry, and the stores Krabb created elsewhere.' > /dev/tty

    if [ -n "$folders" ]; then
        printf '%s\n' 'The home is in:' > /dev/tty
        printf '%s\n' "$folders" | sed 's/^/  /' > /dev/tty
    fi
    printf 'Purge Krabb? [y/N] ' > /dev/tty
    read -r answer < /dev/tty || answer=''

    case "$answer" in
        y | Y | yes | YES) ;;
        *) die 'Nothing was removed.' ;;
    esac

    spaced=true
fi

remove() {
    [ -e "$1" ] || [ -L "$1" ] || return 0
    rm -rf "$1"
    note removed "$1"
}

# A file Krabb saves atomically, with its lock and the sidecars of an interrupted save.
store() {
    case "$1" in
        '') return 0 ;;
        /*) ;;

        *)
            note kept "$1, because it is not an absolute path"
            return 0
            ;;
    esac

    directory=$(dirname "$1")
    name=$(basename "$1")
    remove "$1"

    for sidecar in "$1-wal" "$1-shm" "$1-journal" "$directory/.$name.lock" \
        "$directory/.$name".tmp-* "$directory/.$name".backup-* \
        "$directory/.$name".txn-* "$directory/.$name".live-*; do
        remove "$sidecar"
    done
}

# The memory store keeps its index, a lock named with the extension replaced, and one
# folder of records per scope, named by a 64-character hash, next to the index.
memory() {
    store "$1"
    [ -n "$1" ] && [ "${1#/}" != "$1" ] || return 0

    directory=$(dirname "$1")
    name=$(basename "$1")
    [ "${name%.*}" = "$name" ] || remove "$directory/${name%.*}.lock"

    for scope in "$directory"/records/*; do
        hash=$(basename "$scope")

        case "$hash" in
            *[!0-9a-f]* | '') ;;
            *) [ "${#hash}" -ne 64 ] || [ ! -d "$scope" ] || remove "$scope" ;;
        esac
    done

    rmdir "$directory/records" 2>/dev/null || true
}

# Read before the home goes: the exact keyring entry of every credentials file. The service
# can keep its own copy with its own entry, next to the home's file or a custom one.
service_credentials=$(path KRABB_CREDENTIALS)
shell_credentials=${KRABB_CREDENTIALS:-}
entries=''

# A kept data folder keeps the key its credentials need.
data_credentials=''
[ "$own_data" = false ] || data_credentials="$folder_data/credentials.json"

for credentials in "$service_credentials" "$shell_credentials" "$data_credentials"; do
    [ -f "$credentials" ] && grep -q '"backend": *"keyring"' "$credentials" || continue

    entry=$(sed -n 's/.*"key_id": *"\([0-9a-fA-F]\{64\}\)".*/credentials:\1/p' "$credentials" |
        head -n 1)

    case " $entries " in
        *" $entry "*) ;;
        *) [ -z "$entry" ] || entries="$entries $entry" ;;
    esac
done

if [ "$owned" = true ]; then
    krabb="$prefix/bin/krabb"

    if [ -x "$krabb" ] && "$krabb" service uninstall --yes > /dev/null 2>&1 && [ ! -f "$service" ]
    then
        note removed "$service"
    else
        # Service managers address the unit by name, so stop it only when it is this definition.
        case "$system" in
            Linux)
                loaded=$(systemctl --user show -p FragmentPath --value krabb.service 2>/dev/null) ||
                    loaded=''

                [ "$loaded" != "$service" ] ||
                    systemctl --user disable --now krabb.service > /dev/null 2>&1 || true
                ;;

            Darwin) launchctl bootout "gui/$(id -u)" "$service" > /dev/null 2>&1 || true ;;
        esac

        remove "$service"
        [ "$system" != Linux ] || systemctl --user daemon-reload > /dev/null 2>&1 || true
    fi

    store "$service.credentials.json"
    store "$service.credentials.json.new"
fi

# A daemon started by hand keeps running from a deleted binary, so stop the ones started
# from this installation only.
if command -v pkill > /dev/null 2>&1; then
    pkill -u "$(id -u)" -f "^$daemon( |\$)" > /dev/null 2>&1 || true
fi

remove "$prefix/bin/krabb"
remove "$daemon"
remove "$prefix/bin/.krabb-channel.json"

# The admin rights `krabb init preset` granted live in files only root may change, so they go
# only when this runs as root, and otherwise an administrator removes them.
rule=/etc/sudoers.d/krabb
helper=/Library/PrivilegedHelperTools/it.airscript.krabb.elevate
admin=''

# Under sudo the account is root, and the rule names the person who ran sudo. Only a plain
# account name is matched against it.
user=${SUDO_USER:-$(id -un 2>/dev/null)} || user=''

case "$user" in
    '' | -* | *[!A-Za-z0-9._-]*) user='' ;;
esac

# Each line is compared as text, so no character of the name acts as a pattern.
grants() {
    while IFS= read -r clause || [ -n "$clause" ]; do
        case "$clause" in
            "$1 ALL="*) return 0 ;;
        esac
    done < "$2"

    return 1
}

# Root's helper records the folder of the Krabb it serves, so another installation's stays,
# with the rule that names it. One installed before Krabb recorded its folder is this one's.
if [ "$system" = Darwin ] && [ -e "$helper" ]; then
    served=$(head -n 1 "$helper.programs" 2>/dev/null) || served=''

    if [ -z "$served" ] || [ "$served" -ef "$prefix/bin" ]; then
        admin="$helper $helper.level $helper.programs"
    else
        note kept "$helper, the admin helper of the Krabb at $served"
        rule=''
    fi
fi

# Only root can read the rule, which names one user. Without root, sudo listing a rule that
# needs no password is the sign it may be there.
if [ -n "$rule" ] && [ "$(id -u)" = 0 ] && [ -f "$rule" ]; then
    if [ -n "$user" ] && grants "$user" "$rule"; then
        admin="$rule${admin:+ $admin}"
    else
        note kept "$rule, the sudo rule of another user"
    fi
elif [ -n "$rule" ] && [ "$(id -u)" != 0 ]; then
    if [ -e "$rule" ] || sudo -n -l 2>/dev/null | grep -q NOPASSWD; then
        admin="$rule${admin:+ $admin}"
    fi
fi

if [ -n "$admin" ] && [ "$(id -u)" = 0 ]; then
    # The pieces are the fixed paths above, which hold no spaces.
    for piece in $admin; do
        remove "$piece"
    done
elif [ -n "$admin" ]; then
    note kept "the admin rights \`krabb init preset\` may have granted; an administrator \
removes them with \`sudo rm -f $admin\`"
fi

# Caches and staged updates go even when the home stays.
[ "$own_cache" = false ] || remove "$folder_cache"

if [ "$own_data" = true ]; then
    for staged in "$folder_data"/updates/v*; do
        remove "$staged"
    done
fi

if [ "$purge" = true ]; then
    # Stores at custom paths are files Krabb created; folders such as KRABB_ROOT are not.
    for variable in KRABB_DB KRABB_CREDENTIALS KRABB_CREDENTIALS_KEY KRABB_TIMER; do
        store "$(path "$variable")"
    done

    store "$shell_credentials"
    memory "$(path KRABB_MEMORY)"

    while IFS= read -r folder; do
        [ -z "$folder" ] || remove "$folder"
    done << FOLDERS
$folders
FOLDERS

    for entry in $entries; do
        case "$system" in
            Darwin)
                if security delete-generic-password -s "$label" -a "$entry" > /dev/null 2>&1
                then
                    note removed "the $entry keychain entry"
                fi
                ;;

            Linux)
                if command -v secret-tool > /dev/null 2>&1 &&
                    secret-tool clear service "$label" username "$entry" 2>/dev/null; then
                    note removed "the $entry keyring entry"
                else
                    note kept "the $entry keyring entry; remove it with your keyring manager"
                fi
                ;;
        esac
    done
fi

for variable in KRABB_ROOT KRABB_MEDIA KRABB_CODEX_HOME $moved; do
    value=$(path "$variable")
    [ -z "$value" ] || [ ! -e "$value" ] || note kept "$value from $variable"
done

section

if [ -n "$removed" ]; then
    info "Removed:$removed"
else
    info 'Krabb was not found, so nothing was removed.'
fi

if [ -n "$kept" ]; then
    section
    info "Kept:$kept"
fi

if [ "$purge" = false ] && [ -n "$folders" ]; then
    section
    info 'Kept the Krabb home with your plugins, settings, credentials, and conversations, in:'

    while IFS= read -r folder; do
        [ ! -e "$folder" ] || printf '  %s\n' "$folder"
    done << FOLDERS
$folders
FOLDERS

    info 'Remove them too with `uninstall.sh --purge`.'
fi

section
info 'Remove KRABB_* secrets set in your shell profile, and revoke keys where they were issued.'
