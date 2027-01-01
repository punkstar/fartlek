#!/bin/bash
# Packs an image as it is published (LNX-41). Usage: pack.sh <directory with the image> <directory>
#
# It leaves image.zst, the image's files one after another, and image.txt, what there is to sign.
set -euo pipefail

from="$1"
to="$2"
mkdir -p "$to"
files=("$from/kernel" "$from/initrd" "$from/disk")
cat "${files[@]}" | zstd -q -T0 -12 -f -o "$to/image.zst"
size() { stat --format %s "$1"; }
jq --null-input --compact-output --join-output \
  --argjson version "$(date -u +%Y%m%d%H%M%S)" \
  --argjson size "$(size "$to/image.zst")" \
  --arg sha256 "$(sha256sum "$to/image.zst" | cut -d ' ' -f 1)" \
  --argjson files "[$(size "${files[0]}"),$(size "${files[1]}"),$(size "${files[2]}")]" \
  --arg runner "$(cat "$from/runner-version")" \
  '{what: "fartlek-linux-image", version: $version, size: $size, sha256: $sha256, files: $files, runner: $runner}' \
  > "$to/image.txt"
cat "$to/image.txt"
echo
[ "$(size "$to/image.zst")" -lt 2147483648 ] || { echo "error: GitHub publishes no file of 2 GB or more." >&2; exit 1; }
