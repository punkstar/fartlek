#!/bin/bash
# Starts the image in an emulator, behind the real gateway, with a small program in the place of GitHub's
# runner. Usage: test.sh <arm64 or x64> <directory of the image> <the gateway's example program> [translator]
#
# For x64, the translator is QEMU's qemu-x86_64, linked statically, in the place of the Mac's.
set -euo pipefail

arch="$1"
image="$2"
gateway="$3"
work="$(mktemp -d)"
serving="" listening="" sharing=""
trap 'for it in $serving $listening $sharing; do kill "$it" 2> /dev/null || true; done; rm -rf "$work"' EXIT

if [ "$arch" = arm64 ]; then cat > "$work/run.sh" << 'GUEST'
#!/bin/bash
set -o pipefail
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
# The attack that is also run on a real Mac. Here the Mac is the machine that the emulator runs on.
sudo /opt/runner/attack.py --mac "$OWN_ADDRESS" --port 8077 --cpus 4 --memory 4 --disk 20 \
  --frames 20000 --log 1 | grep -v "attack fills" || echo "FAILED: the attack got somewhere"
echo "all was tried"
GUEST
else cat > "$work/run.sh" << 'GUEST'
#!/bin/bash
# Every program here is translated by a translator that is itself emulated, so this tries less.
set -o pipefail
check() { if timeout 1200 "${@:2}" > /tmp/check 2>&1; then echo "ok: $1, after $SECONDS seconds"; else echo "FAILED ($?): $1, after $SECONDS seconds"; tail -5 /tmp/check; fi; }
# Docker's own command is a Go program, and those for Intel do not run in QEMU on Arm (QEMU's issues 2560 and
# 4083). So this asks Docker itself, over the same socket. The command is tried on a real Mac (C-9).
asks() { curl -sS --fail-with-body --unix-socket /run/docker.sock -H 'Content-Type: application/json' "$@"; }
# in_container <platform> <command…>: what it prints there, with the job's files in /job.
in_container() {
  local id
  asks -X POST "http://docker/images/create?fromImage=alpine&tag=latest&platform=$1" || return
  id="$(jq -n '{Image: "alpine", Cmd: $ARGS.positional, Tty: true, HostConfig: {Binds: ["/opt/runner:/job"]}}' --args -- "${@:2}" \
    | asks -X POST "http://docker/containers/create?platform=$1" -d @- | jq -re .Id)" || return
  asks -X POST "http://docker/containers/$id/start" && asks -X POST "http://docker/containers/$id/wait" \
    && asks "http://docker/containers/$id/logs?stdout=1&stderr=1" | tr -d '\r'
}
export -f asks in_container
check "it is for Intel" test "$(uname -m)" = x86_64
check "its packages are for Intel" test "$(dpkg --print-architecture)" = amd64
check "it runs as the runner's user" test "$(id -un)" = runner
check "it has its registration" test "$ACTIONS_RUNNER_INPUT_JITCONFIG" = cmVnaXN0cmF0aW9u
check "its jobs have the person's variables" grep -qx A=1 /opt/runner/.env
check "it can become root" sudo true
# Only the list that the package is in, because to read all of them takes too long in here.
echo 'deb [signed-by=/usr/share/keyrings/ubuntu-archive-keyring.gpg] http://archive.ubuntu.com/ubuntu noble main' > /tmp/one.list
check "a package is installed" bash -c 'set -e; one="-o Dir::Etc::sourcelist=/tmp/one.list -o Dir::Etc::sourceparts=- -o Acquire::Languages=none"
  sudo apt-get $one update -q; sudo apt-get $one install -q -y hello; file -L /usr/bin/hello | grep x86-64'
check "docker is told that containers are for Intel" test "$DOCKER_DEFAULT_PLATFORM" = linux/amd64
check "docker runs a container for Intel" bash -c 'in_container linux/amd64 uname -m | grep -x x86_64'
echo workspace > /opt/runner/seen
check "a container has the job's files" bash -c 'in_container linux/amd64 cat /job/seen | grep -x workspace'
check "a container for Arm is there when asked for" bash -c 'in_container linux/arm64 uname -m | grep -x aarch64'
echo "all was tried"
GUEST
fi
own="$(hostname -I | cut -d ' ' -f 1)"
sed -i "s/\$OWN_ADDRESS/$own/g" "$work/run.sh"
# Something has to listen there. Nobody would answer on a closed port either.
mkdir "$work/empty"
python3 -m http.server 8077 --bind 0.0.0.0 --directory "$work/empty" > /dev/null 2>&1 &
listening=$!
for _ in $(seq 50); do curl -fsS -o /dev/null "http://$own:8077" 2> /dev/null && break; sleep 0.1; done
curl -fsS -o /dev/null "http://$own:8077"

cp --sparse=always "$image/disk" "$work/disk"
truncate -s 20G "$work/disk"
debugfs -w -f /dev/stdin "$work/disk" 2> /dev/null << EOF2
rm /opt/runner/run.sh
write $work/run.sh /opt/runner/run.sh
sif /opt/runner/run.sh mode 0100755
write $(dirname "$0")/attack/attack.py /opt/runner/attack.py
sif /opt/runner/attack.py mode 0100755
EOF2
printf '{"version":1,"registration":"cmVnaXN0cmF0aW9u","time":%s,"env":{"A":"1"}}' "$(date +%s)" > "$work/settings"
truncate -s 1M "$work/settings"

"$gateway" "$work/gateway" "$work/guest" &
serving=$!
share=()
if [ "$arch" = x64 ]; then
  mkdir "$work/translator"
  cp "$4" "$work/translator/rosetta"
  chmod 755 "$work/translator/rosetta"
  sudo /usr/libexec/virtiofsd --socket-path="$work/share" --shared-dir "$work/translator" &
  sharing=$!
  for _ in $(seq 50); do [ -S "$work/share" ] && break; sleep 0.1; done
  sudo chmod 666 "$work/share"
  # shellcheck disable=SC2054
  share=(-object memory-backend-memfd,id=memory,size=4G,share=on -numa node,memdev=memory
    -chardev "socket,id=share,path=$work/share" -device vhost-user-fs-pci,chardev=share,tag=translator)
fi
# The words that the kernel gets from Fartlek, out of its source.
words="$(tr -d '\n' < "$(dirname "$0")/../crates/fartlek-daemon/src/machine/one.rs" | sed -E 's/.*COMMAND_LINE: &str = "([^"]*)".*/\1/; s/\\ +//g')"
echo "The kernel gets: $words"
timeout "$([ "$arch" = x64 ] && echo 2700 || echo 900)" qemu-system-aarch64 -machine virt,gic-version=3 -cpu max -accel kvm -accel tcg,thread=multi \
  -smp 4 -m 4096 -nodefaults -no-reboot -display none \
  -kernel "$image/kernel" -initrd "$image/initrd" -append "$words" \
  -chardev stdio,id=console -device virtio-serial-pci -device virtconsole,chardev=console \
  -drive "if=none,id=disk,format=raw,file=$work/disk,cache=unsafe" -device virtio-blk-pci,drive=disk,addr=5 \
  -drive "if=none,id=settings,format=raw,readonly=on,file=$work/settings" -device virtio-blk-pci,drive=settings,addr=6 \
  -netdev "dgram,id=net,local.type=unix,local.path=$work/guest,remote.type=unix,remote.path=$work/gateway" \
  -device virtio-net-pci,netdev=net,mac=02:66:6c:6b:00:02 \
  "${share[@]}" -device virtio-rng-pci < /dev/null | tee "$work/console"

if grep -q "FAILED" "$work/console" || ! grep -q "all was tried" "$work/console"; then
  echo "error: The image does not do what it should. Its console is above." >&2
  exit 1
fi
