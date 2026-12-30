#!/usr/bin/env bash
set -euo pipefail

# `krabb-libs/keyring` is left out, because a test of it would open the keyring of the person.
packages=(
    krabb
    krabb-core-zmmzf54v
    krabb-libs-bridge-zmmzf54v
    krabb-desktop
    krabb-libs-log-zmmzf54v
    krabb-openai
    krabb-libs-date-zmmzf54v
    krabb-http
    krabb-webhook
    krabb-libs-text-zmmzf54v
    krabb-libs-file-zmmzf54v
    krabb-libs-migrations-zmmzf54v
    krabb-libs-process-zmmzf54v
    krabb-libs-proof-zmmzf54v
    krabb-runtime-zmmzf54v
    krabb-plugin-anthropic
    krabb-plugin-acp
    krabb-plugin-a2a
    krabb-plugin-runner
    krabb-plugin-ag-ui
    krabb-plugin-openai
    krabb-plugin-codex
    krabb-plugin-gemini
    krabb-plugin-ollama
    krabb-plugin-openrouter
    krabb-plugin-local
    krabb-plugin-mcp
    krabb-plugin-api
    krabb-plugin-memory
    krabb-plugin-discord
    krabb-plugin-signal
    krabb-plugin-slack
    krabb-plugin-telegram
    krabb-plugin-whatsapp
    krabb-plugin-line
    krabb-plugin-sqlite
    krabb-plugin-scheduler
    krabb-plugin-tools
    krabb-plugin-browser
    krabb-plugin-computer
    krabb-plugin-tui
    krabb-plugin-whisper
    krabb-test
)

# Each package runs after the ones it depends on, so the runtime runs before krabb.
platform_packages=(
    krabb-core-zmmzf54v
    krabb-libs-file-zmmzf54v
    krabb-runtime-zmmzf54v
    krabb
)

coverage_profile=${1:-full}
selection=${KRABB_COVERAGE_PACKAGES:-}
package_threshold=${KRABB_COVERAGE_PACKAGE_MIN:-}
runtime_threshold=${KRABB_COVERAGE_RUNTIME_MIN:-}
badge=${KRABB_COVERAGE_BADGE:-}

case "$coverage_profile" in
    full)
        package_threshold=${package_threshold:-80}
        runtime_threshold=${runtime_threshold:-80}
        ;;
    platform)
        packages=("${platform_packages[@]}")
        package_threshold=${package_threshold:-60}
        runtime_threshold=${runtime_threshold:-40}
        ;;
    *)
        printf '[coverage] usage: %s [full|platform]\n' "$0" >&2
        exit 2
        ;;
esac

cargo_command=${CARGO:-cargo}

for threshold in "$package_threshold" "$runtime_threshold"; do
    if ! [[ "$threshold" =~ ^[0-9]+$ ]] || (( threshold > 100 )); then
        printf '[coverage] threshold must be an integer from 0 to 100: %s\n' "$threshold" >&2
        exit 2
    fi
done

if [[ -n "$selection" ]]; then
    selected=()

    for package in "${packages[@]}"; do
        if [[ " $selection " == *" $package "* ]]; then
            selected+=("$package")
        fi
    done

    if (( ${#selected[@]} == 0 )); then
        printf '[coverage] No selected package has a coverage gate in this profile.\n'
        exit 0
    fi

    packages=("${selected[@]}")
fi

# The badge stands for the whole workspace, so a partial or platform run never writes one.
if [[ -n "$badge" && ( -n "$selection" || "$coverage_profile" != full ) ]]; then
    printf '[coverage] Skipping the badge: only a full run of every package writes it.\n'
    badge=
fi

summaries=
if [[ -n "$badge" ]]; then
    summaries=$(mktemp -d)
    trap 'rm -rf "$summaries"' EXIT
fi

printf '[coverage] package line threshold: %s%%\n' "$package_threshold"
printf '[coverage] runtime line threshold: %s%%\n' "$runtime_threshold"
printf '[coverage] profile: %s\n' "$coverage_profile"

failures=()

for package in "${packages[@]}"; do
    printf '[coverage] %s\n' "$package"

    threshold=$package_threshold
    if [[ "$package" == krabb-runtime-zmmzf54v ]]; then
        threshold=$runtime_threshold
    fi

    package_args=(-p "$package")
    if [[ "$package" == krabb-test ]]; then
        # Fixtures are exercised by consumers; each consumer has its own production gate above.
        for consumer in krabb-plugin-openai krabb-plugin-telegram krabb-plugin-discord; do
            package_args+=(-p "$consumer" --exclude-from-report "$consumer")
        done
    fi

    # Other workspace executables can retain outdated coverage maps for this package.
    if "$cargo_command" llvm-cov clean --workspace --locked && \
        "$cargo_command" llvm-cov --no-fail-fast --fail-under-lines "$threshold" \
        --locked "${package_args[@]}"; then
        # A badge that cannot be counted is dropped; it must never stop the gates themselves.
        if [[ -n "$summaries" ]] && ! "$cargo_command" llvm-cov report --json --summary-only \
            --locked -p "$package" --output-path "$summaries/$package.json"; then
            printf '[coverage] Dropping the badge: %s could not be summarized.\n' "$package" >&2
            summaries=
        fi

        continue
    else
        status=$?
        failures+=("$package (exit $status)")
        printf '[coverage] %s failed; continuing with remaining packages.\n' "$package" >&2
    fi
done

if (( ${#failures[@]} > 0 )); then
    printf '\n[coverage] %s package(s) failed:\n' "${#failures[@]}" >&2

    for failure in "${failures[@]}"; do
        printf '[coverage]   - %s\n' "$failure" >&2
    done

    exit 1
fi

printf '[coverage] All package tests and coverage gates passed.\n'

if [[ -n "$summaries" ]]; then
    python3 - "$badge" "$summaries"/*.json <<'PY'
import json
import sys

badge, *summaries = sys.argv[1:]
count = covered = 0

for summary in summaries:
    with open(summary, encoding='utf-8') as file:
        lines = json.load(file)['data'][0]['totals']['lines']

    count += lines['count']
    covered += lines['covered']

percent = 100 * covered / count if count else 0.0
colors = [(90, 'brightgreen'), (80, 'green'), (70, 'yellow'), (0, 'red')]
color = next(name for floor, name in colors if percent >= floor)
endpoint = {'schemaVersion': 1, 'label': 'Coverage', 'message': f'{percent:.1f}%', 'color': color}

with open(badge, 'w', encoding='utf-8') as file:
    json.dump(endpoint, file)
    file.write('\n')

print(f'[coverage] Workspace line coverage: {percent:.1f}% ({covered} of {count} lines).')
PY
fi
