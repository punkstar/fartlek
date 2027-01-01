#!/bin/bash
# Spike S-4. The first and only program of the Linux machine. It measures, writes what it finds
# to its console, and stays, or ends the machine, as the kernel's command line says.
export PATH=/usr/sbin:/usr/bin
mount -t devtmpfs dev /dev; mount -t proc proc /proc; mount -t sysfs sys /sys
exec >/dev/hvc0 2>&1 </dev/null
# The guest may begin with its clock at 0, and bash takes a number with a 0 in front for octal.
ms() { echo $((10#$(date +%s%N) / 1000000)); }
say() { echo "guest: $*"; }
mb() { awk -v k="$1:" '$1 == k { print int($2 / 1024) " MB" }' /proc/meminfo; }

read -r up _ </proc/uptime
say "started, $up seconds after its kernel"
say "kernel $(uname -r), $(nproc) processors, $(mb MemTotal) of memory, $(mb MemAvailable) available"
say "its clock says $(date -u)"
say "network devices: $(ls /sys/class/net | tr '\n' ' ')"
say "shared directories: $(grep -c virtiofs /proc/mounts)"

disk() {
  [ -b /dev/vda ] || { say "disk: none"; return; }
  say "disk: it began with: $(head -c 12 /dev/vda | tr -d '\0')"
  local from; from=$(ms)
  dd if=/dev/zero of=/dev/vda bs=1M seek=1 count=512 conv=fsync status=none && say "disk: wrote 512 MB in $(($(ms) - from)) ms"
  printf 'guest-wrote' >/dev/vda; sync
}

network() {
  [ -e /sys/class/net/eth0 ] || { say "network: none"; return; }
  # Gives eth0 the address 192.168.77.2 and a route for everything through 192.168.77.1.
  perl -e '
    use Socket;
    socket(my $s, AF_INET, SOCK_DGRAM, 0) or die "socket: $!";
    sub in { pack("S n a4 x8", AF_INET, 0, inet_aton($_[0])) }
    sub ask { ioctl($s, $_[0], $_[1]) or die sprintf("ioctl %x: %s\n", $_[0], $!) }
    ask(0x8916, pack("a16 a16 x8", "eth0", in("192.168.77.2")));
    ask(0x891c, pack("a16 a16 x8", "eth0", in("255.255.255.0")));
    ask(0x8914, pack("a16 s x22", "eth0", 0x1 | 0x40));
    ask(0x890b, pack("x8 a16 a16 a16 S x6 x8 x8 s x6 x8 x8 x8 x8", in("0.0.0.0"), in("192.168.77.1"), in("0.0.0.0"), 3, 0));
  ' || { say "network: eth0 could not be set up"; return; }
  sleep 1
  local to
  for to in 192.168.77.1/22 1.1.1.1/443 $(arg hosts | tr , ' '); do
    if timeout 3 bash -c "exec 3<>/dev/tcp/$to" 2>/dev/null; then say "network: REACHED $to"; else say "network: did not reach $to"; fi
  done
  local from; from=$(ms)
  if dd if=/dev/zero bs=1400 count=300000 status=none >/dev/udp/192.168.77.1/9; then
    say "network: sent 420 MB in $(($(ms) - from)) ms"
  fi
}

memory() {
  mount -t tmpfs -o size=80% tmpfs /mnt
  say "memory: taking 600 MB"; dd if=/dev/urandom of=/mnt/fill bs=1M count=600 status=none; say "memory: taken"
  sleep 15
  rm /mnt/fill; echo 3 >/proc/sys/vm/drop_caches; say "memory: given back"
}

arg() { tr ' ' '\n' </proc/cmdline | sed -n "s/^spike\.$1=//p"; }

case "$(arg do)" in
  measure) disk; network; memory ;;
  disk) disk ;;
  load)
    say "load: every processor busy, and most of the memory in use"
    for _ in $(seq "$(nproc)"); do while :; do :; done & done
    mount -t tmpfs -o size=80% tmpfs /mnt; dd if=/dev/urandom of=/mnt/fill bs=1M status=none 2>/dev/null ;;
esac
say "ready"
n=0
while :; do sleep 60; n=$((n + 1)); say "alive for $n minutes"; done
