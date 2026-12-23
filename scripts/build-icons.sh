#!/bin/bash
set -euo pipefail
cd -P "$(dirname "$0")/.."
command -v rsvg-convert >/dev/null || { echo "请先安装 librsvg（brew install librsvg）" >&2; exit 1; }
[[ ! -L dist ]] || exit 1
mkdir -p dist
stage=$(mktemp -d dist/.icons.XXXXXXXX)
trap 'rm -rf "$stage"' EXIT
icons="$stage/RustSnap.iconset"
mkdir "$icons"
for size in 16 32 128 256 512; do
    for scale in 1 2; do
        suffix=""
        if [[ $scale == 2 ]]; then suffix="@2x"; fi
        pixels=$((size * scale))
        rsvg-convert -w "$pixels" -h "$pixels" assets/RustSnap.svg \
            -o "$icons/icon_${size}x${size}${suffix}.png"
    done
done
iconutil -c icns "$icons" -o "$stage/RustSnap.icns"
for file in RustSnap.iconset RustSnap.icns; do
    if [[ -e dist/$file || -L dist/$file ]]; then mv "dist/$file" "$stage/old-$file"; fi
    mv "$stage/$file" "dist/$file"
done
