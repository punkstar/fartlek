#!/bin/bash
# Builds the image of a Linux machine (LNX-40). Usage: build.sh <directory>
#
# It needs an Arm Linux with Docker, as root. It leaves a kernel, an initrd and a disk in the directory.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
out="$1"
mkdir -p "$out"
work="$(mktemp -d)"
container=""
finish() {
  [ -z "$container" ] || docker rm "$container" > /dev/null
  rm -rf "$work"
}
trap finish EXIT

release="$(curl -fsSL ${GITHUB_TOKEN:+-H "Authorization: Bearer $GITHUB_TOKEN"} https://api.github.com/repos/actions/runner/releases/latest)"
version="$(jq -r '.tag_name | ltrimstr("v")' <<< "$release")"
digest="$(jq -r --arg name "actions-runner-linux-arm64-$version.tar.gz" '.assets[] | select(.name == $name).digest | ltrimstr("sha256:")' <<< "$release")"
[ "${#digest}" = 64 ] || { echo "error: GitHub published no checksum for its runner $version." >&2; exit 1; }
echo "GitHub's runner $version, $digest"

docker build --pull --platform linux/arm64 --tag fartlek-linux \
  --build-arg RUNNER_VERSION="$version" --build-arg RUNNER_SHA256="$digest" "$here"
container="$(docker create fartlek-linux)"
mkdir "$work/root"
docker export "$container" | tar -x -C "$work/root" --numeric-owner

# What Docker puts there for its own containers.
rm -f "$work/root/.dockerenv"
echo fartlek > "$work/root/etc/hostname"
printf '127.0.0.1 localhost fartlek\n' > "$work/root/etc/hosts"
# The gateway is the name server. Containers in the machine get the same one.
rm -f "$work/root/etc/resolv.conf"
echo 'nameserver 10.77.0.1' > "$work/root/etc/resolv.conf"

# Apple's framework starts a kernel that is not compressed.
kernel="$(echo "$work"/root/boot/vmlinuz-*)"
gunzip -c "$kernel" > "$out/kernel" 2> /dev/null || cp "$kernel" "$out/kernel"
[ "$(head -c 60 "$out/kernel" | tail -c 4)" = ARMd ] || { echo "error: $kernel is not a plain Arm kernel." >&2; exit 1; }
cp "$work"/root/boot/initrd.img-* "$out/initrd"
rm -rf "$work"/root/boot/*

# Large enough for what is in it, and a little more. Each machine's own is made larger.
size="$(du -sm --apparent-size "$work/root" | cut -f 1)"
rm -f "$out/disk"
truncate -s "$((size * 5 / 4 + 512))M" "$out/disk"
# A disk can be made 1,000 times larger than it was. 60 GB and more need no such luck.
mkfs.ext4 -q -F -L fartlek -m 0 -E lazy_itable_init=1,resize=268435456 -d "$work/root" "$out/disk"
chmod 644 "$out/kernel" "$out/initrd" "$out/disk"
echo "$version" > "$out/runner-version"
ls -lsh "$out"
