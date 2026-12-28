#!/bin/sh
# Packs runtimes/linux32 and runtimes/linux64 (tools/linux-runtimes.sh collected them) for the full
# Linux package: open-arcade-loader-linux-runtimes.tar.zst, the same bytes for the same files.
# Upload it to a release, then write its line in tools/linux/runtimes.release.
# Usage: tools/linux/pack-runtimes.sh [OUT]
set -e
cd "$(dirname "$0")/../.."
out=${1:-open-arcade-loader-linux-runtimes.tar.zst}
tar --sort=name --owner=0 --group=0 --numeric-owner --mtime=@0 -cf - runtimes/linux32 runtimes/linux64 \
    | zstd -q -19 -f -o "$out"
sha256sum "$out"
