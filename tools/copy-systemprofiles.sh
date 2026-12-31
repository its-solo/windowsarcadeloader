#!/bin/sh
# Copies systemprofiles/ into a package (DEST, made by it) without the work in progress games: the
# profiles with a line `wip: true`, their files/<gameid>/ folder and their lines of
# exe-index.yaml. Used by .github/workflows/release.yml and tools/batocera/install-openarcadeloader.sh.
# Usage: tools/copy-systemprofiles.sh DEST
set -e
[ -n "$1" ] || { echo "usage: $0 DEST" >&2; exit 1; }
[ ! -e "$1" ] || { echo "$0: $1 exists" >&2; exit 1; }
src=$(dirname "$0")/../systemprofiles
cp -r "$src" "$1"
for profile in "$1"/*/*.yaml; do
    grep -qE '^wip: true[[:space:]]*$' "$profile" || continue
    id=$(basename "$profile" .yaml)
    rm -rf "$profile" "$(dirname "$profile")/files/$id"
    sed -i "/^- {game: $id,/d" "$1/exe-index.yaml"
    echo "work in progress, left out: $id"
done
