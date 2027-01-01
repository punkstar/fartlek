#!/bin/bash
# Starts the image in an emulator, behind the real gateway, with a small program in the place of GitHub's
# runner. Usage: test.sh <directory of the image> <the gateway's example program>
set -euo pipefail

image="$1"
gateway="$2"
work="$(mktemp -d)"
serving=""
trap '[ -z "$serving" ] || kill "$serving" 2> /dev/null || true; rm -rf "$work"' EXIT

cat > "$work/run.sh" << 'GUEST'
#!/bin/bash
# What the job could see and do.
check() { if "${@:2}" > /tmp/check 2>&1; then echo "ok: $1"; else echo "FAILED: $1"; head -5 /tmp/check; fi; }
reaches() { timeout 10 bash -c "exec 3<>/dev/tcp/$1/$2"; }
nowhere() { ! reaches "$@"; }
check "it runs as the runner's user" test "$(id -un)" = runner
check "it has its registration" test "$ACTIONS_RUNNER_INPUT_JITCONFIG" = cmVnaXN0cmF0aW9u
check "its jobs have the person's variables" grep -qx A=1 /opt/runner/.env
check "its clock is right" test "$(date +%Y)" -ge 2027
check "its disk has grown" test "$(df --output=size -BG / | tail -1 | tr -dc 0-9)" -ge 18
check "there is nothing shared with it" bash -c '! grep -E "virtiofs|9p" /proc/mounts'
check "a name is found" getent ahostsv4 github.com
check "the public internet is there" curl -fsS -o /dev/null https://github.com
check "its gateway has no open port" nowhere 10.77.0.1 22
check "the local network is not there" nowhere 192.168.1.1 80
check "the cloud's own address is not there" nowhere 169.254.169.254 80
check "the gateway's own machine is not there" nowhere "$OWN_ADDRESS" 22
check "docker runs a container" docker run --rm alpine true
check "a container has the public internet" docker run --rm alpine wget -q -O /dev/null https://github.com
check "it can become root" sudo true
echo "all was tried"
GUEST
own="$(hostname -I | cut -d ' ' -f 1)"
sed -i "s/\$OWN_ADDRESS/$own/" "$work/run.sh"

cp --sparse=always "$image/disk" "$work/disk"
truncate -s 20G "$work/disk"
debugfs -w -f /dev/stdin "$work/disk" 2> /dev/null << EOF2
rm /opt/runner/run.sh
write $work/run.sh /opt/runner/run.sh
sif /opt/runner/run.sh mode 0100755
EOF2
printf '{"version":1,"registration":"cmVnaXN0cmF0aW9u","time":%s,"env":{"A":"1"}}' "$(date +%s)" > "$work/settings"
truncate -s 1M "$work/settings"

"$gateway" "$work/gateway" "$work/guest" &
serving=$!
# The words that the kernel gets from Fartlek, out of its source.
words="$(tr -d '\n' < "$(dirname "$0")/../crates/fartlek-daemon/src/machine/one.rs" | sed -E 's/.*COMMAND_LINE: &str = "([^"]*)".*/\1/; s/\\ +//g')"
echo "The kernel gets: $words"
timeout 900 qemu-system-aarch64 -machine virt,gic-version=3 -cpu max -accel kvm -accel tcg,thread=multi \
  -smp 4 -m 4096 -nodefaults -no-reboot -display none \
  -kernel "$image/kernel" -initrd "$image/initrd" -append "$words" \
  -chardev stdio,id=console -device virtio-serial-pci -device virtconsole,chardev=console \
  -drive "if=none,id=disk,format=raw,file=$work/disk,cache=unsafe" -device virtio-blk-pci,drive=disk,addr=5 \
  -drive "if=none,id=settings,format=raw,readonly=on,file=$work/settings" -device virtio-blk-pci,drive=settings,addr=6 \
  -netdev "dgram,id=net,local.type=unix,local.path=$work/guest,remote.type=unix,remote.path=$work/gateway" \
  -device virtio-net-pci,netdev=net,mac=02:66:6c:6b:00:02 \
  -device virtio-rng-pci < /dev/null | tee "$work/console"

if grep -q "FAILED" "$work/console" || ! grep -q "all was tried" "$work/console"; then
  echo "error: The image does not do what it should. Its console is above." >&2
  exit 1
fi
