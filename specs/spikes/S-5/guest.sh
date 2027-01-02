#!/bin/bash
# Spike S-5. The first and only program of the Linux machine, which is Ubuntu for Arm. It gives Linux
# the Mac's translator for Intel programs, tries it on an Ubuntu for Intel in /x64, writes what it
# finds to its console, and ends the machine.
export PATH=/usr/sbin:/usr/bin
mount -t devtmpfs dev /dev; mount -t proc proc /proc; mount -t sysfs sys /sys; mount -t tmpfs tmp /tmp
exec >/dev/hvc0 2>&1 </dev/null
say() { echo "guest: $*"; }
finish() { say "done"; sleep 1; echo o >/proc/sysrq-trigger; sleep 60; }
ms() { echo $((${EPOCHREALTIME/./} / 1000)); }
# try <what it is> <command…>: whether it ended well, how long it took, and the end of what it printed.
try() {
  local what="$1" from status out; shift
  from=$(ms); out=$(timeout 90 "$@" 2>&1); status=$?
  [ $status = 0 ] && status=ok || status="FAILED ($status)"
  say "$status: $what, $(($(ms) - from)) ms: $(tail -n 3 <<<"$out" | tr '\n' ' ' | cut -c 1-300)"
}

say "kernel $(uname -rm), $(nproc) processors, $(awk '/MemTotal/ {print int($2 / 1024)}' /proc/meminfo) MB"

# Both modules come compressed, and the kernel unpacks them itself (4). 273 is finit_module.
mkdir /modules
dpkg-deb --fsys-tarfile /files/modules.deb |
  tar -xm -C /modules --strip-components=5 --wildcards '*/fs/binfmt_misc.ko.zst' '*/fs/fuse/virtiofs.ko.zst'
for module in fs/binfmt_misc fs/fuse/virtiofs; do
  perl -e 'open(my $f, "<", $ARGV[0]) or die "$!\n"; my $no = ""; syscall(273, fileno($f), $no, 4) == 0 or die "$!\n"' \
    "/modules/$module.ko.zst" || say "FAILED: the module $module"
done

mkdir /translator
mount -t virtiofs translator /translator || { say "FAILED: nothing is shared"; finish; }
say "shared: $(find /translator -printf '%P %M %U:%G %s, ')"
say "mounted as: $(grep /translator /proc/mounts)"

mount -t binfmt_misc binfmt /proc/sys/fs/binfmt_misc
# The numbers are Apple's. O, C, F and P are its credentials, fix-binary and preserve.
# shellcheck disable=SC2028
echo ':x64:M::\x7fELF\x02\x01\x01\x00\x00\x00\x00\x00\x00\x00\x00\x00\x02\x00\x3e\x00:\xff\xff\xff\xff\xff\xfe\xfe\x00\xff\xff\xff\xff\xff\xff\xff\xff\xfe\xff\xff\xff:/translator/rosetta:OCFP' \
  >/proc/sys/fs/binfmt_misc/register || { say "FAILED: Linux did not take the translator"; finish; }

mkdir /x64 /arm
for side in x64 arm; do
  tar -xm -C /$side -f /files/$side.tar.gz
  mkdir -p /$side/runner
  tar -xm -C /$side/runner -f /files/runner-$side.tar.gz ./bin ./externals
  chown -R 1001:1001 /$side/runner
  for it in proc sys dev tmp; do mount --rbind /$it /$side/$it; done
done
rm -r /files

inside() { local side="$1"; shift; chroot --userspec=1001:1001 "/$side" env HOME=/tmp DOTNET_SYSTEM_GLOBALIZATION_INVARIANT=1 "$@"; }
try "what processor a job sees" inside x64 uname -m
try "which packages it gets" inside x64 dpkg --print-architecture
install -m 4755 /x64/usr/bin/id /x64/usr/bin/root-id
try "a program that becomes root, as sudo does" inside x64 sh -c 'root-id | grep euid=0'
# shellcheck disable=SC2012
node=$(cd /x64/runner/externals && ls -d node[0-9][0-9] | tail -n 1)
# shellcheck disable=SC2016
work='const c = require("crypto"), { execSync } = require("child_process");
  let n = 0; for (let i = 0; i < 3e8; i++) n = (n + i * 7) | 0;
  const h = c.createHash("sha256"); const b = Buffer.alloc(1 << 20); for (let i = 0; i < 500; i++) h.update(b);
  console.log(process.arch, n, h.digest("hex").slice(0, 8), execSync("uname -m").toString().trim())'
for side in arm x64; do
  try "$side: GitHub's runner says its version" inside $side /runner/bin/Runner.Listener --version
  try "$side: and again" inside $side /runner/bin/Runner.Listener --version
  try "$side: $node, which actions are written for" inside $side "/runner/externals/$node/bin/node" -e "$work"
  try "$side: 500 short programs" inside $side bash -c 'for _ in {1..500}; do /usr/bin/true; done'
  # shellcheck disable=SC2016
  try "$side: a loop in Perl" inside $side perl -e 'my %h; $h{$_ % 9973} += $_ for 1 .. 2e7; print $h{1}'
  try "$side: packing 200 MB" inside $side bash -c 'head -c 200M /dev/zero | tr "\0" "a" | gzip -6 | wc -c'
done

# What a job, which can become root in its machine, can do to what is shared. It comes
# last, because nothing could be translated after a change that macOS allowed.
mount -o remount,rw /translator
for change in 'touch /translator/new' 'mkdir /translator/new' 'ln -s /etc/passwd /translator/new' \
  'rm /translator/rosetta' 'mv /translator/rosetta /translator/new' 'chmod 777 /translator/rosetta' \
  'dd if=/dev/zero of=/translator/rosetta bs=1 count=1 conv=notrunc status=none'; do
  if $change 2>/tmp/why; then say "share: FAILED, this was allowed: $change"; else say "share: refused: $change ($(sed 's/.*: //' /tmp/why))"; fi
done
finish
