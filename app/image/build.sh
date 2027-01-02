#!/bin/bash
# Builds the image of a Linux machine (LNX-40), as root, on a Linux with Docker.
#
#   build.sh job <file>               what a job finds, for the processor of this computer, as a tar
#   build.sh arm64 <directory>        the image for arm64: a kernel, an initrd and a disk. Needs an Arm Linux
#   build.sh x64 <directory> <file>   the image for x64 (LNX-65), with the tar that "job" made on an Intel one
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
what="$1"
out="$2"
case "$what" in
  job) ;;
  arm64 | x64) mkdir -p "$out" ;;
  *) echo "error: There is nothing called $what to build." >&2; exit 1 ;;
esac
case "$(uname -m)" in
  aarch64) arch=arm64 platform=linux/arm64 ;;
  x86_64) arch=x64 platform=linux/amd64 ;;
  *) echo "error: There is no runner for a $(uname -m)." >&2; exit 1 ;;
esac
[ "$what" = job ] || [ "$arch" = arm64 ] || { echo "error: An image is built on an Arm Linux." >&2; exit 1; }
work="$(mktemp -d)"
container=""
finish() {
  [ -z "$container" ] || docker rm "$container" > /dev/null
  rm -rf "$work"
}
trap finish EXIT

release="$(curl -fsSL ${GITHUB_TOKEN:+-H "Authorization: Bearer $GITHUB_TOKEN"} https://api.github.com/repos/actions/runner/releases/latest)"
version="$(jq -r '.tag_name | ltrimstr("v")' <<< "$release")"
digest="$(jq -r --arg name "actions-runner-linux-$arch-$version.tar.gz" '.assets[] | select(.name == $name).digest | ltrimstr("sha256:")' <<< "$release")"
[ "${#digest}" = 64 ] || { echo "error: GitHub published no checksum for its runner $version." >&2; exit 1; }
echo "GitHub's runner $version, $digest"

target=machine
[ "$what" != job ] || target=job
docker build --pull --platform "$platform" --target "$target" --tag fartlek-linux \
  --build-arg RUNNER_ARCH="$arch" --build-arg RUNNER_VERSION="$version" --build-arg RUNNER_SHA256="$digest" "$here"
container="$(docker create fartlek-linux)"
if [ "$what" = job ]; then
  docker export "$container" > "$out"
  exit
fi
mkdir "$work/root"
docker export "$container" | tar -x -C "$work/root" --numeric-owner

if [ "$what" = x64 ]; then
  mkdir "$work/root/x64"
  tar -x -C "$work/root/x64" --numeric-owner -f "$3"
  # The runner is where Docker, which is for Arm, can also find its files. Each of these is mounted into /x64.
  rm -rf "$work/root/opt/runner"
  mv "$work/root/x64/opt/runner" "$work/root/opt/runner"
  mkdir "$work/root/x64/opt/runner"
  # Docker's socket belongs to the group of the machine, which may have another number.
  group="$(sed -n 's/^docker:x:\([0-9]*\):.*/\1/p' "$work/root/etc/group")"
  sed -i "s/^docker:x:[0-9]*:/docker:x:$group:/" "$work/root/x64/etc/group"
  cp -R "$here/files-x64/." "$work/root/"
fi

for root in "$work/root" "$work/root/x64"; do
  [ -d "$root" ] || continue
  # What Docker puts there for its own containers.
  rm -f "$root/.dockerenv"
  echo fartlek > "$root/etc/hostname"
  printf '127.0.0.1 localhost fartlek\n' > "$root/etc/hosts"
  # The gateway is the name server. Containers in the machine get the same one.
  rm -f "$root/etc/resolv.conf"
  echo 'nameserver 10.77.0.1' > "$root/etc/resolv.conf"
done

mv "$work/root/opt/runner/.fartlek-version" "$work/runner-version"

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
mv "$work/runner-version" "$out/runner-version"
ls -lsh "$out"
