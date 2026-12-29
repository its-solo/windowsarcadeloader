#!/bin/sh
# Collects the system libraries of tools/linux-runtimes.txt, and the ones they need, into
# runtimes/linux32 and runtimes/linux64 (the Linux loader's library path, linuxloader.library_path):
# the Linux loader's games then run on a desktop without the 32-bit libraries Batocera has.
# The host keeps its glibc, GL driver (Mesa or NVIDIA) and ALSA (libasound loads the host's
# plugins, PipeWire's default device among them, built for the host's own libasound: a copy
# fails with "wrong ELF class" or a missing ALSA_1.2.x version): never copied. 32-bit games run
# with Batocera's libstdc++ / libgcc as there (WMMT3 crashes in a desktop's newer libstdc++), and
# its old ones (libstdc++.so.5: America's Army) from the Lindbergh loader's extralibs; 64-bit
# ones keep the host's.
# Source: a Batocera system (its /lib32 and /usr/lib), over ssh (SSH: the command, e.g.
# "ssh -o ControlPath=... root@batocera.local") or a local root (ROOT: its target/ tree).
# Usage: SSH="ssh root@batocera.local" tools/linux-runtimes.sh   (or ROOT=/path tools/...)
#        tools/linux-runtimes.sh --debian   then: the 32-bit ones Batocera has not, from Debian
#        tools/linux-runtimes.sh --check FOLDER   a package's folder: every library of the list, and
#                                 those they need, in its runtimes/ or linuxloader/, or the host's
# The full Linux package has them from a release's file (tools/linux/runtimes.release): after a new
# collection, pack them (tools/linux/pack-runtimes.sh), upload that file, update runtimes.release.
set -e
# (readelf's words are translated)
export LC_ALL=C
cd "$(dirname "$0")/.."
HOST_LIBS='^(libc\.so|libm\.so|libdl\.so|libpthread\.so|librt\.so|ld-linux|libresolv\.so|libutil\.so|libGL\.so|libGLX|libEGL|libGLdispatch|libOpenGL|libGLES|libvulkan|libdrm|libgbm|libnvidia|libasound|libanl|libBrokenLocale|libmvec|libthread_db|linux-gate|linux-vdso)'
# the host's C++ runtime for its 64-bit games only
HOST_LIBS64='^(libstdc\+\+\.so|libgcc_s\.so)'
check() { # package folder
    bad=0
    for bits in 32 64; do
        dir=$1/runtimes/linux$bits
        [ -d "$dir" ] || { echo "no $dir" >&2; return 1; }
        needed=$(for f in "$dir"/* "$1"/linuxloader/*.so* "$1"/linuxloader/ll-deps/*.so* "$1"/linuxloader/ll-deps/fallback/*.so*; do
            [ -L "$f" ] || ! readelf -h "$f" 2>/dev/null | grep -q "Class: *ELF$bits" || readelf -dW "$f" | sed -n 's/.*(NEEDED).*\[\(.*\)\]/\1/p'; done)
        for name in $( (echo "$needed"; awk -v b="$bits" '$1 == b { print $2 }' tools/linux-runtimes.txt) | sort -u); do
            echo "$name" | grep -Eq "$HOST_LIBS" && continue
            [ "$bits" = 64 ] && echo "$name" | grep -Eq "$HOST_LIBS64" && continue
            for f in "$dir/$name" "$1/linuxloader/$name" "$1/linuxloader/ll-deps/$name" "$1/linuxloader/ll-deps/fallback/$name"; do
                # (its file there: a link to none, or the other architecture's, is not it)
                readelf -h "$f" 2>/dev/null | grep -q "Class: *ELF$bits" && continue 2
            done
            echo "linux$bits: $name missing" >&2
            bad=1
        done
    done
    return $bad
}
# The 32-bit libraries Batocera has not (its libpulse's own library, in 64-bit only there: no
# PulseAudio for the 32-bit games; what the Linux loader's libsndfile needs), from Debian 13 (the
# same PulseAudio 17.0, glibc 2.38 as the others), their packages' SHA-256 checked:
# <soname> <package>
DEBIAN32='libpulsecommon-17.0.so libpulse0
libasyncns.so.0 libasyncns0
libsystemd.so.0 libsystemd0
libcap.so.2 libcap2
libX11-xcb.so.1 libx11-xcb1
libopus.so.0 libopus0
libFLAC.so.14 libflac14
libvorbisenc.so.2 libvorbisenc2'
debian() {
    url=https://deb.debian.org/debian
    tmp=$(mktemp -d)
    trap 'rm -rf "$tmp"' EXIT
    curl -fsS "$url/dists/trixie/main/binary-i386/Packages.xz" | xz -d > "$tmp/Packages"
    echo "$DEBIAN32" | while read -r name package; do
        field() { awk -v RS= -v p="Package: $package" 'index($0, p "\n") == 1' "$tmp/Packages" | sed -n "s/^$1: //p"; }
        mkdir "$tmp/$package"
        curl -fsS -o "$tmp/$package.deb" "$url/$(field Filename)"
        echo "$(field SHA256)  $tmp/$package.deb" | sha256sum -c --quiet -
        (cd "$tmp/$package" && ar x "../$package.deb" && tar xf data.tar.*)
        real=$(readlink -f "$(find "$tmp/$package" -name "$name" | head -1)")
        file=$(basename "$real")
        rm -f "runtimes/linux32/$name"
        cp "$real" "runtimes/linux32/$file"
        [ "$file" = "$name" ] || ln -sfn "$file" "runtimes/linux32/$name"
        echo "linux32: $name ($package $(field Version))"
    done
}
if [ "$1" = --debian ]; then debian; exit; fi
if [ "$1" = --check ]; then check "${2:?folder}"; exit; fi
remote() {
    if [ -n "$SSH" ]; then $SSH "$1"; else (cd "${ROOT:?set SSH or ROOT}" && sh -c "$1"); fi
}
# the real file of a library on the source, by its name: its first folder that has it
find_lib() { # bits name
    if [ "$1" = 32 ]; then dirs="/lib32 /lib32/extralibs /lib32/pulseaudio /usr/bin/lindbergh/extralibs"; else dirs="/usr/lib /lib /usr/lib/pulseaudio"; fi
    remote "for d in $dirs; do p=\${ROOTPFX:-}\$d/$2; [ -e \"\$p\" ] && { readlink -f \"\$p\"; exit 0; }; done; exit 1" 2>/dev/null
}
fetch() { # real path -> local file
    if [ -n "$SSH" ]; then $SSH "cat '$1'" > "$2"; else cp "$ROOT$1" "$2"; fi
}
collect() { # bits
    out=runtimes/linux$1
    mkdir -p "$out"
    todo=$(awk -v b="$1" '$1 == b { print $2 }' tools/linux-runtimes.txt)
    seen=""
    while [ -n "$todo" ]; do
        next=""
        for name in $todo; do
            case " $seen " in *" $name "*) continue ;; esac
            seen="$seen $name"
            echo "$name" | grep -Eq "$HOST_LIBS" && continue
            [ "$1" = 64 ] && echo "$name" | grep -Eq "$HOST_LIBS64" && continue
            if ! real=$(find_lib "$1" "$name"); then echo "linux$1: $name not found on the source" >&2; continue; fi
            file=$(basename "$real")
            [ -f "$out/$file" ] || fetch "$real" "$out/$file"
            [ "$file" = "$name" ] || ln -sfn "$file" "$out/$name"
            # (Batocera's 32-bit folders may hold the 64-bit one: libpulsecommon)
            if ! readelf -h "$out/$file" | grep -q "Class: *ELF$1"; then
                echo "linux$1: $name on the source is not $1-bit" >&2
                rm -f "$out/$file" "$out/$name"
                continue
            fi
            next="$next $(readelf -dW "$out/$file" 2>/dev/null | sed -n 's/.*(NEEDED).*\[\(.*\)\]/\1/p')"
        done
        todo=$next
    done
    echo "runtimes/linux$1: $(ls "$out" | wc -l) files, $(du -sh "$out" | cut -f1)"
}
collect 32
collect 64
