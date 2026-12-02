#!/usr/bin/env bash
# Fetch the complete pinned Source2Viewer and ValvePak fixture trees.
# HEATEL_S2V_FIXTURES_DIR may override the default ignored cache under temp/.
set -euo pipefail

here=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd -P)
manifest=$here/s2v_fixtures.tsv
cache=${HEATEL_S2V_FIXTURES_DIR:-$here/../temp/s2v-fixtures}
mkdir -p -- "$cache"
cache=$(cd -- "$cache" && pwd -P)
stage=$(mktemp -d -- "$cache/.fetch.XXXXXXXX")
trap 'rm -rf -- "$stage"' EXIT

fetch_tree() {
    local id=$1 repository=$2 upstream_directory=$3 strip=$4
    local commit checks archive relative
    commit=$(awk -v id="$id" '$1 == "#" && $2 == id { print $3 }' "$manifest")
    if [[ ! $commit =~ ^[0-9a-f]{40}$ ]]; then
        printf 's2v fixtures: missing commit pin for %s\n' "$id" >&2
        return 1
    fi

    checks=$stage/$id.sha256
    awk -F '\t' -v prefix="$id/" 'index($2, prefix) == 1 { print $1 "  " $2 }' \
        "$manifest" > "$checks"
    test -s "$checks"
    if (cd -- "$cache" && sha256sum --check --strict --status "$checks" 2>/dev/null); then
        printf '%s %s: verified %s cached files\n' "$id" "$commit" "$(wc -l < "$checks")"
        return
    fi

    archive=$stage/$id.tar.gz
    curl --fail --silent --show-error --location --retry 3 \
        "https://codeload.github.com/ValveResourceFormat/$repository/tar.gz/$commit" \
        --output "$archive"
    mkdir -- "$stage/$id"
    tar -xzf "$archive" -C "$stage/$id" --strip-components="$strip" \
        --no-same-owner --no-same-permissions "$repository-$commit/$upstream_directory"
    (cd -- "$stage" && sha256sum --check --strict --quiet "$checks")

    while IFS=$'\t' read -r _ relative; do
        [[ $relative == "$id/"* ]] || continue
        mkdir -p -- "$cache/${relative%/*}"
        mv -fT -- "$stage/$relative" "$cache/$relative"
    done < "$manifest"
    printf '%s %s: downloaded and verified %s files\n' "$id" "$commit" "$(wc -l < "$checks")"
}

fetch_tree vrf ValveResourceFormat Tests/Files 3
fetch_tree valvepak ValvePak ValvePak/ValvePak.Test/Files 4
