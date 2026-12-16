#!/usr/bin/env sh
set -eu

usage() {
    printf '%s\n' 'Usage: install.sh [PLUGIN[@VERSION]]'
    printf '%s\n' 'Install Krabb core from a release, or one official plugin from the plugin index.'
    printf '%s\n' \
        'Environment: KRABB_CHANNEL (stable, unstable, main, or next), KRABB_VERSION,' \
        'KRABB_REF (a commit, for main or next),' \
        'KRABB_REPOSITORY (a fork or mirror for main or next to build from),' \
        'KRABB_RELEASE_BASE (core), KRABB_PREFIX, KRABB_BIN.'
}

die() {
    printf '[ERROR] %s\n' "$*" >&2
    exit 2
}

info() {
    printf '[INFO] %s\n' "$*"
}

if [ "$#" -eq 1 ] && { [ "$1" = '--help' ] || [ "$1" = '-h' ]; }; then
    usage
    exit 0
fi
[ "$#" -le 1 ] || {
    usage >&2
    exit 2
}

plugin=${1:-core}
id=${plugin%%@*}
pin=${plugin#"$id"}

invalid="Plugin ID '$plugin' is not valid."

case "$id" in
    '' | [![:lower:][:digit:]]* | *[![:lower:][:digit:]-]*) die "$invalid" ;;
esac

case "$pin" in
    '') ;;
    @ | @*[![:alnum:].-]*) die "$invalid" ;;
esac

if [ -n "${KRABB_PREFIX:-}" ]; then
    prefix=$KRABB_PREFIX
else
    [ -n "${HOME:-}" ] || die 'HOME is not set; configure KRABB_PREFIX.'
    prefix="$HOME/.local"
fi

case "$plugin" in
    core@*) die 'Set KRABB_VERSION to choose a Krabb version.' ;;
esac

if [ "$plugin" != core ]; then
    [ -z "${KRABB_VERSION:-}" ] || \
        die "KRABB_VERSION applies to Krabb itself; install a plugin version with $id@VERSION."
    [ -z "${KRABB_RELEASE_BASE:-}" ] || \
        die 'KRABB_RELEASE_BASE applies to Krabb itself; plugins come from the plugin index.'
    krabb=${KRABB_BIN:-"$prefix/bin/krabb"}
    if [ ! -x "$krabb" ]; then
        krabb=$(command -v krabb || true)
    fi
    [ -n "$krabb" ] && [ -x "$krabb" ] || \
        die 'Install the Krabb core before installing an official plugin.'
    "$krabb" plugin install "$plugin" --yes
    info "Installed plugin $plugin."
    exit 0
fi

repository=${KRABB_REPOSITORY:-https://github.com/krabblab/krabb}
uninstaller=https://krabb.sh/uninstall.sh

# A pinned release candidate implies the unstable channel unless one is named; the release
# path settles that once it knows the version.
channel=${KRABB_CHANNEL:-stable}

# Main builds main, the current release line, and next builds the coming release. Main was
# called mainline until 0.2, so that name still installs it.
if [ "$channel" = mainline ]; then
    info 'The mainline channel is now called main, so KRABB_CHANNEL=main installs it.'
    channel=main
fi

case "$channel" in
    stable | unstable) branch='' ;;
    main) branch=main ;;
    next) branch=next ;;
    edge)
        die 'The edge channel is now main and next, which build those branches; set KRABB_CHANNEL' \
            'to one of them.' ;;
    *) die "KRABB_CHANNEL '$channel' is not a channel; use stable, unstable, main, or next." ;;
esac

[ -n "$branch" ] || [ -z "${KRABB_REF:-}" ] || \
    die 'KRABB_REF chooses the commit main or next builds; set KRABB_CHANNEL to one of them.'
[ -n "$branch" ] || [ -z "${KRABB_REPOSITORY:-}" ] || \
    die 'KRABB_REPOSITORY is the repository main or next builds from; set KRABB_CHANNEL to one of' \
        'them.'

# The same addresses Krabb accepts when it records the repository, checked before a long build.
# Git would read one that starts with a dash as an option, and a password in the address would
# be saved, printed, and logged.
authority=${repository#*://}
case "${repository%%://*}://${authority%%/*}" in
    https://*@* | ssh://*:*@*)
        die 'KRABB_REPOSITORY must not hold credentials; give Git a credential helper instead.' ;;
esac

valid=false

case "$repository" in
    -* | *[[:cntrl:]]*) ;;
    https://?* | ssh://?* | file://?* | /*) valid=true ;;
    *@*:?*) case "${repository%%:*}" in */*) ;; *@*) valid=true ;; esac ;;
esac

[ "$valid" = true ] || die "KRABB_REPOSITORY '$repository' is not a repository address."
[ -z "$branch" ] || [ -z "${KRABB_VERSION:-}" ] || \
    die "$channel builds from source, so leave KRABB_VERSION unset."

# An installed Krabb changes only through `krabb update`, which keeps a recovery point and
# restarts what runs; installing over it would skip both. Another version or channel takes an
# uninstall first.
if [ -e "$prefix/bin/krabb" ]; then
    die "Krabb is already installed in $prefix/bin.
Update it with \`krabb update\`.
For a clean install, such as another version or channel, uninstall it first with \`curl -fsSL $uninstaller | sh\`, which keeps your home, then run this installer again."
fi

for command in awk curl find install mkdir mktemp mv tar tr; do
    command -v "$command" >/dev/null 2>&1 || die "The $command command is required."
done

os=$(uname -s | tr '[:upper:]' '[:lower:]')
arch=$(uname -m)
case "$arch" in
    x86_64|amd64) target_arch=x86_64 ;;
    aarch64|arm64) target_arch=aarch64 ;;
    *) die "Unsupported architecture: '$arch'." ;;
esac
case "$os" in
    linux) target_os=unknown-linux-gnu; archive_format=tar.gz ;;
    darwin) target_os=apple-darwin; archive_format=tar.gz ;;
    *) die 'Use install.ps1 on Windows.' ;;
esac

# Puts the krabb and krabb-daemon binaries at BINARY and DAEMON into place.
place() {
    mkdir -p "$prefix/bin"
    install -m 0755 "$binary" "$prefix/bin/.krabb.tmp.$$"
    mv -f "$prefix/bin/.krabb.tmp.$$" "$prefix/bin/krabb"
    install -m 0755 "$daemon" "$prefix/bin/.krabb-daemon.tmp.$$"
    mv -f "$prefix/bin/.krabb-daemon.tmp.$$" "$prefix/bin/krabb-daemon"
    info "Installed krabb and krabb-daemon in $prefix/bin."
}

# Records the channel, then says how to reach and set up Krabb.
finish() {
    case ":$PATH:" in
        *":$prefix/bin:"*) ;;

        *)
            line="export PATH=\"$prefix/bin:\$PATH\""

            # Terminal.app opens bash as a login shell, which reads ~/.bash_profile, not ~/.bashrc.
            case "${SHELL:-}" in
                */zsh) profile='~/.zshrc' ;;
                */bash) [ "$target_os" = apple-darwin ] && profile='~/.bash_profile' || profile='~/.bashrc' ;;
                */fish) profile='~/.config/fish/config.fish' line="fish_add_path $prefix/bin" ;;
                *) profile='~/.profile' ;;
            esac

            printf '\n'
            info "Add $prefix/bin to your PATH by adding this line to $profile, then open a new terminal:"
            printf '%s\n' "$line"
            ;;
    esac

    printf '\n'
    info 'Set up Krabb with `krabb init`.'
}

tmp=''
cleanup() {
    [ -z "$tmp" ] || rm -rf "$tmp"
}
trap cleanup EXIT

if [ -n "$branch" ]; then
    for command in git cargo; do
        command -v "$command" >/dev/null 2>&1 || \
            die "$channel builds Krabb on this machine, which needs $command; install Git and Rust \
(https://rustup.rs), then try again."
    done

    # The branch's newest commit, or the one KRABB_REF names on it.
    commit=${KRABB_REF:-}

    if [ -n "$commit" ]; then
        case "$commit" in
            *[!0-9a-f]*) die "'$commit' is not a commit; use 7 to 40 of its hexadecimal digits." ;;
        esac

        [ "${#commit}" -ge 7 ] && [ "${#commit}" -le 40 ] || \
            die "'$commit' is not a commit; use 7 to 40 of its hexadecimal digits."
    fi

    tmp=$(mktemp -d)
    source="$tmp/source"

    info "Cloning $branch from $repository."
    git clone --quiet --filter=blob:none --no-checkout --branch "$branch" "$repository" "$source" ||
        die "Cannot clone $branch from $repository; check the branch and the connection."

    revision=${commit:-HEAD}

    git -C "$source" merge-base --is-ancestor "$revision" HEAD 2>/dev/null ||
        die "Commit $commit is not on $branch."
    git -C "$source" checkout --quiet --detach "$revision" ||
        die "Cannot check out $revision of $branch."

    full=$(git -C "$source" rev-parse HEAD)
    short=$(git -C "$source" rev-parse --short=7 HEAD)

    info "Building Krabb from $branch at $short; the first build takes a while."
    (
        cd "$source" &&
            KRABB_COMMIT=$full CARGO_TARGET_DIR="$source/target" \
                cargo build --release --locked -p krabb -p krabb-daemon
    ) || die "Cargo could not build Krabb from $branch at $short."

    binary="$source/target/release/krabb"
    daemon="$source/target/release/krabb-daemon"
    place

    status=0
    "$prefix/bin/krabb" update --adopt "$channel" --source "$source" 2>"$tmp/adopt" || status=$?

    # Main was called mainline until 0.2, so a commit from before then answers that main is not
    # a channel and knows only mainline. Any other failure is the answer to show.
    if [ "$status" -ne 0 ] && [ "$channel" = main ] &&
        grep -q '[Mm]ain is not a channel Krabb can follow' "$tmp/adopt"; then
        status=0
        "$prefix/bin/krabb" update --adopt mainline --source "$source" 2>"$tmp/adopt" ||
            status=$?
    fi

    # A commit from before the main and next channels rejects their names as a usage error,
    # exit 2, and knows them as the edge channel on their branch; any other answer is shown.
    if [ "$status" -eq 2 ]; then
        status=0
        "$prefix/bin/krabb" update --adopt edge --branch "$branch" --source "$source" ||
            status=$?
    else
        cat "$tmp/adopt" >&2
    fi

    # Without its record the build would follow a published channel, so it does not stay.
    if [ "$status" -ne 0 ]; then
        rm -f "$prefix/bin/krabb" "$prefix/bin/krabb-daemon"
        die 'Krabb could not keep the clone it was built from, so it was removed again; try again.'
    fi

    finish
    exit 0
fi


valid_version() {
    printf '%s\n' "$1" | awk \
        '$0 ~ /^[0-9]+\.[0-9]+\.[0-9]+([.-][0-9A-Za-z.-]+)?$/ { valid = 1 } END { exit !valid }' || \
        die "Version '$1' is not valid. Use a version such as 0.1.0 or 0.1.0-rc.1."
}


# Stable releases are what releases/latest serves; before the first one, name the newest
# pre-release so the user can pin it.
prerelease() {
    list=$(curl --fail --silent --location --max-time 30 \
        "${KRABB_RELEASE_LIST:-https://api.github.com/repos/krabblab/krabb/releases?per_page=1}") ||
        return 0

    # A stable newest release means the download failed for another reason.
    printf '%s\n' "$list" | grep -q '"prerelease": *true' || return 0

    newest=$(printf '%s\n' "$list" |
        sed -n 's/.*"tag_name": *"v\{0,1\}\([^"]*\)".*/\1/p' | head -n 1)

    # The tag goes into a command the user copies, so it must be a plain version.
    printf '%s\n' "$newest" | awk '$0 ~ /^[0-9]+\.[0-9]+\.[0-9]+([.-][0-9A-Za-z.-]+)?$/ { ok = 1 }
        END { exit !ok }' || return 0

    # The variable must reach sh, not curl, so it goes after the pipe or is exported first.
    die "No stable Krabb release is published yet.
The newest release candidate is $newest; follow release candidates with this command:
  curl -fsSL $script | KRABB_CHANNEL=unstable sh
KRABB_CHANNEL goes after the pipe so sh receives it, or export it first."
}

# The newest release of any kind, which the unstable channel follows.
newest() {
    list=$(curl --fail --silent --location --max-time 30 \
        "${KRABB_RELEASE_LIST:-https://api.github.com/repos/krabblab/krabb/releases?per_page=1}") ||
        die 'Cannot reach the Krabb release list; check the connection or set KRABB_VERSION.'

    printf '%s\n' "$list" |
        sed -n 's/.*"tag_name": *"v\{0,1\}\([^"]*\)".*/\1/p' | head -n 1
}

target="$target_arch-$target_os"
name=krabb
releases=https://github.com/krabblab/krabb/releases
script=https://krabb.sh/install.sh

# A copy attached to a release names that release here, so it installs the release it came from.
stamp=''
requested=${KRABB_VERSION:-$stamp}

if [ -z "$requested" ] && [ "$channel" = unstable ] &&
    { [ -z "${KRABB_RELEASE_BASE:-}" ] || [ -n "${KRABB_RELEASE_LIST:-}" ]; }; then
    requested=$(newest)
    [ -n "$requested" ] || die 'The Krabb release list names no release.'
fi

if [ -n "$stamp" ] && [ -n "${KRABB_VERSION:-}" ] && [ "${KRABB_VERSION#v}" != "$stamp" ]; then
    info "KRABB_VERSION=$KRABB_VERSION overrides this installer's release $stamp."
fi

if [ -n "$requested" ]; then
    version=${requested#v}
    valid_version "$version"
    base=${KRABB_RELEASE_BASE:-"$releases/download/v$version"}
    missing="Cannot reach Krabb $version; check the version and the connection."
else
    version=''
    base=${KRABB_RELEASE_BASE:-"$releases/latest/download"}
    missing='Cannot reach the latest Krabb release; check the connection or set KRABB_VERSION.'
fi
[ -z "${KRABB_RELEASE_BASE:-}" ] || missing="Cannot download SHA256SUMS from $base."
base=${base%/}
case "$base" in
    https://*|file://*) ;;
    *) die 'KRABB_RELEASE_BASE must use https:// or file://.' ;;
esac
tmp=$(mktemp -d)

curl --fail --silent --show-error --location --retry 3 \
    --connect-timeout 10 --max-time 120 \
    "$base/SHA256SUMS" -o "$tmp/SHA256SUMS" || {
    [ -n "$version" ] || { [ -n "${KRABB_RELEASE_BASE:-}" ] && [ -z "${KRABB_RELEASE_LIST:-}" ]; } ||
        prerelease
    die "$missing"
}

if [ -z "$version" ]; then
    suffix="-$target.$archive_format"
    # Krabb's archive is krabb-v…, or krabb-core-v… in releases before 0.2.
    latest=$(awk -v suffix="$suffix" '
        { file = $2; sub(/^\*/, "", file) }
        (index(file, "krabb-v") == 1 || index(file, "krabb-core-v") == 1) &&
            substr(file, length(file) - length(suffix) + 1) == suffix {
            print file
            exit
        }
    ' "$tmp/SHA256SUMS")
    version=${latest#krabb-core-v}
    version=${version#krabb-v}
    version=${version%"$suffix"}
    [ -n "$version" ] || die "The latest Krabb release has no build for $target."
    valid_version "$version"
    [ -n "${KRABB_RELEASE_BASE:-}" ] || base="$releases/download/v$version"
fi

# Releases before 0.2 publish Krabb's archive only under its old name.
archive_name="krabb-v$version-$target.$archive_format"
awk -v archive="$archive_name" '$2 == archive || $2 == "*" archive { found = 1 } END { exit !found }' \
    "$tmp/SHA256SUMS" || archive_name="krabb-core-v$version-$target.$archive_format"

info "Downloading $archive_name."
curl --fail --silent --show-error --location --retry 3 \
    --connect-timeout 10 --max-time 120 \
    "$base/$archive_name" -o "$tmp/$archive_name" || die "Cannot download $archive_name."

expected=$(awk -v archive="$archive_name" '$2 == archive || $2 == "*" archive { print $1; exit }' \
    "$tmp/SHA256SUMS")
[ -n "$expected" ] || die "Checksum is missing for '$archive_name'."

if command -v sha256sum >/dev/null 2>&1; then
    actual=$(sha256sum "$tmp/$archive_name" | awk '{ print $1 }')
elif command -v shasum >/dev/null 2>&1; then
    actual=$(shasum -a 256 "$tmp/$archive_name" | awk '{ print $1 }')
else
    die 'The sha256sum or shasum command is required.'
fi
[ "$actual" = "$expected" ] || die "Checksum verification failed for '$archive_name'."

tar -xzf "$tmp/$archive_name" -C "$tmp"
binary=$(find "$tmp" -type f -name "$name" -print -quit)
[ -n "$binary" ] || die "Archive does not contain '$name'."
daemon=$(find "$tmp" -type f -name "krabb-daemon" -print -quit)
[ -n "$daemon" ] || die "Archive does not contain 'krabb-daemon'."
case "$version" in
    *-*)
        [ -n "${KRABB_CHANNEL:-}" ] || channel=unstable
        [ "$channel" = unstable ] ||
            die "Krabb $version is a release candidate; set KRABB_CHANNEL=unstable for it."
        ;;
esac

place

# A record left by a newer release would outlast one that cannot write its own.
rm -f "$prefix/bin/.krabb-channel.json"

# Releases from before channels were recorded do not know --adopt and follow the channel their
# version implies; any other failure says what went wrong.
if ! adopted=$("$prefix/bin/krabb" update --adopt "$channel" 2>&1); then
    case "$adopted" in
        *--adopt*) info "Krabb $version follows the channel its version implies." ;;
        *)
            info "Krabb could not record the $channel channel: $adopted"
            info 'It follows the channel its version implies until you uninstall and install it again.'
            ;;
    esac
fi

finish
