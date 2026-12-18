# Run the TUI on a throwaway database with test data up to today
demo:
    #!/usr/bin/env bash
    set -euo pipefail
    cargo build --quiet
    tmp=$(mktemp -d)
    trap 'rm -rf "$tmp"' EXIT
    # Where clockout keeps its data and config: XDG dirs on Linux, HOME on macOS.
    export HOME=$tmp XDG_DATA_HOME=$tmp XDG_CONFIG_HOME=$tmp
    clockout() { target/debug/clockout "$@" >/dev/null; }
    for n in 7 6 5 4 3 2 1; do
        day=$(date -d "-$n day" +%F)
        case $(date -d "$day" +%u) in
            6 | 7) ;;
            3) clockout absence add --date "$day" --reason sick ;;
            *)
                clockout log 08:00-12:00 --date "$day"
                clockout log "12:30-$((15 + n % 3)):30" --date "$day"
                ;;
        esac
    done
    clockout log 08:00-12:00
    clockout start 12:30
    target/debug/clockout
