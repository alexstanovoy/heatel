#!/usr/bin/env bash
# The gate script of this repository: every check a change must pass, in order, stopping at the first failure.
#
#   tools/gate.sh
#
# Steps: ignored-audit (every #[ignore]d test has a step that runs it), fuzz-check (the fuzz targets compile), clippy and test
# (all features, profile test-release), fixture verification, install-tests (ignored asset suites),
# determinism-pins (two more processes per pin suite), deny, then fmt.
# A step that does not run fails the gate; nothing is skipped quietly.
# Environment:
#   HEATEL_DOTA_PATH=DIR  the `dota 2 beta` folder, when it is not in the usual Steam places
#   GATE_STEP_LOG=FILE   append the seconds each step took to FILE (tab separated)
#   HEATEL_S2V_FIXTURES_DIR=DIR  the pinned cache, when it is not under temp/s2v-fixtures
#   GATE_LOGS=DIR        where each step's output goes (default: temp/gate under the repository)
# Prints GATE-OK when every step ran and passed, GATE-FAIL <step> (with the tail of its output) otherwise.
set -uo pipefail
here=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)
cd "$here" || exit 2
logs=${GATE_LOGS:-$here/temp/gate}
mkdir -p "$logs"

step() { # name command...
    local name=$1
    shift
    echo "== $name"
    local began=$SECONDS
    "$@" > "$logs/$name.log" 2>&1
    local rc=$?
    [ -z "${GATE_STEP_LOG:-}" ] || printf '%s\t%s\t%s\t%s\t%s\n' "$(date +%FT%T)" "$(basename -- "$here")" "$name" "$((SECONDS - began))" "$rc" >> "$GATE_STEP_LOG"
    if [ $rc -ne 0 ]; then
        tail -n 40 "$logs/$name.log"
        echo "GATE-FAIL $name (full output: $logs/$name.log)"
        exit 1
    fi
    grep -E '^test result' "$logs/$name.log" | awk '{p += $4; f += $6; i += $8} END {if (NR) print "   " p " passed, " f " failed, " i " ignored"}'
}

has_install() {
    local library
    [ -n "${HEATEL_DOTA_PATH:-}" ] && [ -f "$HEATEL_DOTA_PATH/game/dota/pak01_dir.vpk" ] && return 0
    for library in "$HOME/.var/app/com.valvesoftware.Steam/.local/share/Steam/steamapps/common" \
        "$HOME/.steam/steam/steamapps/common" "$HOME/.local/share/Steam/steamapps/common"; do
        [ -f "$library/dota 2 beta/game/dota/pak01_dir.vpk" ] && return 0
    done
    return 1
}

repeat_pins() {
    local run
    for run in 2 3; do
        echo "Pin process $run of 3 (synthetic)"
        cargo test --workspace --profile test-release --all-features --test determinism_pins || return
        echo "Pin process $run of 3 (Dota and Source2Viewer)"
        cargo test --workspace --release --all-features --test determinism_pins -- --ignored || return
    done
}

step ignored-audit tools/ignored_audit.sh
step fuzz-check fuzz/fuzz.sh check
step clippy cargo clippy --workspace --all-targets --all-features -- -D warnings
step test cargo test --workspace --profile test-release --all-features
if ! has_install; then
    echo "GATE-FAIL install-tests (no Dota 2 install: the ignored tests that read it cannot run)"
    exit 1
fi
step s2v-verify tools/fetch_s2v_fixtures.sh --verify
step install-tests cargo test --workspace --release --all-features -- --ignored
step determinism-pins repeat_pins
step deny cargo deny check
step fmt cargo fmt --all --check
echo "GATE-OK"
