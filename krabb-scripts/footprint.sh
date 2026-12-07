#!/usr/bin/env bash
set -euo pipefail

usage() {
    printf '%s\n' 'Usage: krabb-scripts/footprint.sh [--seconds N]'
    printf '%s\n' 'Report the memory and idle CPU of a running Krabb on this Linux machine, with the'
    printf '%s\n' 'board, RAM, OS, and Krabb version, as Markdown to paste into an issue.'
}

die() {
    printf '[ERROR] %s\n' "$*" >&2
    exit 2
}

seconds=60

while (($# > 0)); do
    case "$1" in
        --seconds)
            (($# >= 2)) || die "Option '--seconds' requires a number."
            [[ "$2" =~ ^[1-9][0-9]{0,3}$ ]] || die "Seconds must be a whole number from 1 to 9999."
            seconds=$2
            shift 2
            ;;
        --help|-h)
            (($# == 1)) || die "Option '$1' cannot be combined with other arguments."
            usage
            exit 0
            ;;
        *)
            die "Unknown option '$1'. Use --help for usage."
            ;;
    esac
done

[[ -r /proc/meminfo ]] || die "This script reads /proc, so it runs on Linux only."

for command in awk getconf id pgrep uname; do
    command -v "$command" >/dev/null 2>&1 || die "The $command command is required."
done

daemon=$(pgrep -x -u "$(id -u)" krabb-daemon | head -n 1 || true)
[[ -n "$daemon" ]] || die "Krabb is not running. Start it, let it settle, then run this again."

# Plugins run as the daemon's children; only Krabb's own processes are counted, and a daemon
# without plugins is fine.
plugins=$(pgrep -P "$daemon" '^krabb-plugin-' || true)

resident_kib() {
    # A process that just ended has no resident size, which counts as none.
    awk '/^VmRSS:/ { size = $2 } END { print size + 0 }' "/proc/$1/status" 2>/dev/null \
        || printf '0\n'
}

cpu_ticks() {
    # The command name may hold spaces, so fields are counted after its closing parenthesis.
    awk '{ sub(/^.*\) /, ""); print $12 + $13 }' "/proc/$1/stat" 2>/dev/null || printf '0\n'
}

sum() {
    local measure=$1 total=0 pid

    shift

    for pid in "$@"; do
        total=$((total + $("$measure" "$pid")))
    done

    printf '%s\n' "$total"
}

before_daemon=$(cpu_ticks "$daemon")
# shellcheck disable=SC2086
before_plugins=$(sum cpu_ticks $plugins)

sleep "$seconds"

after_daemon=$(cpu_ticks "$daemon")
# shellcheck disable=SC2086
after_plugins=$(sum cpu_ticks $plugins)

daemon_kib=$(resident_kib "$daemon")
# shellcheck disable=SC2086
plugins_kib=$(sum resident_kib $plugins)

ticks=$(getconf CLK_TCK)

cpu_share() {
    awk -v used="$1" -v ticks="$ticks" -v seconds="$seconds" \
        'BEGIN { printf "%.2f%%", used / ticks / seconds * 100 }'
}

# Boards name themselves in the device tree; PCs and virtual machines in DMI.
if [[ -r /proc/device-tree/model ]]; then
    board=$(tr -d '\0' < /proc/device-tree/model)
else
    board=$(cat /sys/class/dmi/id/product_name 2>/dev/null || printf 'unknown')
fi
memory=$(awk '/^MemTotal:/ { printf "%d MiB", $2 / 1024 }' /proc/meminfo)
system=$(. /etc/os-release 2>/dev/null && printf '%s' "${PRETTY_NAME:-unknown}" || printf 'unknown')
# Run through `curl | bash`, a command that read stdin would swallow the rest of this script.
version=$(krabb version </dev/null 2>/dev/null | head -n 1 || printf 'unknown')
plugin_count=$(printf '%s\n' "$plugins" | awk 'NF { count++ } END { print count + 0 }')

printf '%s\n' '### Krabb Footprint'
printf '\n'
printf '| Board | RAM | OS | Arch | Krabb | Daemon | Plugins | Idle CPU |\n'
printf '| --- | --- | --- | --- | --- | --- | --- | --- |\n'
printf '| %s | %s | %s | %s | %s | %d MiB | %d MiB (%d) | %s and %s |\n' \
    "$board" "$memory" "$system" "$(uname -m)" "$version" \
    $((daemon_kib / 1024)) $((plugins_kib / 1024)) "$plugin_count" \
    "$(cpu_share $((after_daemon - before_daemon)))" \
    "$(cpu_share $((after_plugins - before_plugins)))"
printf '\n'
printf 'Memory is resident (RSS) after the run; idle CPU is the daemon, then its plugins, as a\n'
printf 'share of one core over a %ss window.\n' "$seconds"
