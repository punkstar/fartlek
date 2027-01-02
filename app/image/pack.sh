#!/bin/bash
# Packs an image as it is published (LNX-41). Usage: pack.sh <arm64 or x64> <directory with the image> <directory>
#
# It leaves image.zst, the image's files one after another, and image.txt, what there is to sign.
set -euo pipefail

# The signed part says which of the two it is (LNX-65). The name of the first is older than the second.
case "$1" in
  arm64) what=fartlek-linux-image ;;
  x64) what=fartlek-linux-image-x64 ;;
  *) echo "error: There is no image for $1." >&2; exit 1 ;;
esac
from="$2"
to="$3"
mkdir -p "$to"
files=("$from/kernel" "$from/initrd" "$from/disk")
cat "${files[@]}" | zstd -q -T0 -12 -f -o "$to/image.zst"
size() { stat --format %s "$1"; }
jq --null-input --compact-output --join-output \
  --arg what "$what" \
  --argjson version "$(date -u +%Y%m%d%H%M%S)" \
  --argjson size "$(size "$to/image.zst")" \
  --arg sha256 "$(sha256sum "$to/image.zst" | cut -d ' ' -f 1)" \
  --argjson files "[$(size "${files[0]}"),$(size "${files[1]}"),$(size "${files[2]}")]" \
  --arg runner "$(cat "$from/runner-version")" \
  '{what: $what, version: $version, size: $size, sha256: $sha256, files: $files, runner: $runner}' \
  > "$to/image.txt"
cat "$to/image.txt"
echo
[ "$(size "$to/image.zst")" -lt 2147483648 ] || { echo "error: GitHub publishes no file of 2 GB or more." >&2; exit 1; }
