#!/bin/bash
# Spike S-5: whether whole Linux jobs can run as x64 on a Mac with Apple silicon.
# Run without arguments for the steps. README.md says what each one does.
set -u

here="$(cd "$(dirname "$0")" && pwd)"
results="$here/results"
build="$here/build"
root=/private/var/fartlek-spike-x64
label=tech.nickjones.fartlek-spike.x64
user=_fartlek-spike-x64
cloud=https://cloud-images.ubuntu.com/releases/noble/release-20261213/unpacked
base=https://cdimage.ubuntu.com/ubuntu-base/releases/noble/release
ports=http://ports.ubuntu.com/ubuntu-ports/pool/main/l/linux

say() { printf '\n%s\n' "$*"; }
stop() { printf 'Stopped: %s\n' "$*" >&2; exit 1; }

# Runs a command, and writes down what it was, what it printed and how it ended.
record() {
  local file="$1" status; shift
  { printf '\n$ %s\n' "$*"; "$@" 2>&1; status=$?; echo "[exit $status]"; } | tee -a "$results/$file"
}

need_root() { [ "$(id -u)" = 0 ] || stop "this step needs sudo: sudo $0 $step"; }
exists() { dscl . -read "/$1/$2" >/dev/null 2>&1; }

free_id() {
  local taken n
  taken=" $( (dscl . -list /Users UniqueID; dscl . -list /Groups PrimaryGroupID) | awk '{print $2}' | tr '\n' ' ')"
  for ((n = 499; n >= 450; n--)); do
    case "$taken" in *" $n "*) ;; *) echo "$n"; return ;; esac
  done
  return 1
}

# fetch <address> <file to make> <its SHA-256>
fetch() {
  [ -f "$build/$2" ] || curl -fL --progress-bar -o "$build/$2" "$1" || stop "$1 could not be downloaded."
  echo "$3  $build/$2" | shasum -a 256 -c - || stop "$build/$2 is not the file it should be. Delete it and try again."
}

# Everything but the program. It also works on a Linux, which is where the guest was tried.
guest() {
  local release version side arch digest
  mkdir -p "$build/extra/files"
  fetch $cloud/ubuntu-24.04-server-cloudimg-arm64-vmlinuz-generic vmlinuz 73d8d133e8992c398b0295ee4f2398f589a746e4ec6afad5407ae5b8e556865c
  fetch $ports/linux-modules-6.8.0-155-generic_6.8.0-155.155_arm64.deb extra/files/modules.deb 55ef059894d12e08c128676ec099011913e1dc15a68cf70e7a06bb0c242e51cd
  fetch $base/ubuntu-base-24.04.5-base-arm64.tar.gz extra/files/arm.tar.gz a91d5a93010193712d346d761372b7c9db6dfcf093893161c64ca107f05914f2
  fetch $base/ubuntu-base-24.04.5-base-amd64.tar.gz extra/files/x64.tar.gz e77b6f10c2590cef872b33ee9f635a0e3fd1f57fb074c0e52b5c7f56147a0c86
  if [ -z "${RUNNERS_ARE_THERE:-}" ]; then
    release="$(curl -fsSL ${GITHUB_TOKEN:+-H "Authorization: Bearer $GITHUB_TOKEN"} https://api.github.com/repos/actions/runner/releases/latest)" || stop "GitHub did not say what its newest runner is."
    version="$(jq -r '.tag_name | ltrimstr("v")' <<<"$release")"
    for side in arm x64; do
      arch=$side; [ $side = x64 ] || arch=arm64
      digest="$(jq -r --arg name "actions-runner-linux-$arch-$version.tar.gz" '.assets[] | select(.name == $name).digest | ltrimstr("sha256:")' <<<"$release")"
      [ "${#digest}" = 64 ] || stop "GitHub published no checksum for its runner $version."
      fetch "https://github.com/actions/runner/releases/download/v$version/actions-runner-linux-$arch-$version.tar.gz" "extra/files/runner-$side.tar.gz" "$digest"
    done
  fi
  gunzip -c "$build/vmlinuz" >"$build/kernel" || stop "the kernel could not be unpacked."
  install -m 755 "$here/guest.sh" "$build/extra/init"
  # The archive goes from one format into the other. Nothing of it is unpacked here.
  "${TAR:-tar}" -C "$build/extra" --format newc -cf "$build/initrd" "@$build/extra/files/arm.tar.gz" init files \
    || stop "the guest's files could not be packed."
}

prepare() {
  [ "$(id -u)" != 0 ] || stop "this step is run without sudo."
  mkdir -p "$results" "$build"
  guest
  record prepare.txt sw_vers
  record prepare.txt swiftc -O -swift-version 5 -o "$build/machine" "$here/machine.swift"
  record prepare.txt codesign --force --options runtime --sign - --entitlements "$here/machine.entitlements" "$build/machine"
  [ -x "$build/machine" ] || stop "the program was not built. $results/prepare.txt says why."
  say "Next: sudo $0 run"
}

run() {
  need_root
  [ -x "$build/machine" ] || stop "run '$0 prepare' first."
  if exists Users $user || [ -e $root ]; then stop "there is something left of an earlier run. Run: sudo $0 cleanup"; fi
  say "This makes the hidden user $user, the directory $root and the service $label.
The service runs one Linux machine with 4 processors and 6 GB of memory for a few minutes.
Then all three are removed again."
  printf 'Type yes to go on: '
  local answer id file=$root/service.plist; read -r answer
  [ "$answer" = yes ] || stop "nothing was done."
  id=$(free_id) || stop "no free id between 450 and 499."
  mkdir -p "$results"; rm -f "$results/run.txt"
  trap remove EXIT
  record run.txt dscl . -create /Groups/$user PrimaryGroupID "$id"
  record run.txt dscl . -create /Users/$user UniqueID "$id"
  record run.txt dscl . -create /Users/$user PrimaryGroupID "$id"
  record run.txt dscl . -create /Users/$user NFSHomeDirectory $root/home
  record run.txt dscl . -create /Users/$user UserShell /usr/bin/false
  record run.txt dscl . -create /Users/$user Password '*'
  record run.txt dscl . -create /Users/$user IsHidden 1
  mkdir -m 755 $root || stop "$root could not be made."
  install -d -o "$id" -g "$id" -m 700 $root/home
  install -o root -g wheel -m 755 "$build/machine" $root/machine
  install -o root -g wheel -m 644 "$build/kernel" "$build/initrd" $root/
  cat >$file <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict><key>Label</key><string>$label</string><key>UserName</key><string>$user</string>
<key>StandardOutPath</key><string>$root/home/console.txt</string><key>StandardErrorPath</key><string>$root/home/console.txt</string>
<key>ProgramArguments</key><array><string>$root/machine</string><string>$root/kernel</string><string>$root/initrd</string></array>
<key>RunAtLoad</key><true/></dict></plist>
PLIST
  chown root:wheel $file; chmod 644 $file
  record run.txt launchctl bootstrap system $file
  local n seen=0 now
  for ((n = 0; n < 600; n++)); do
    [ -f $root/home/console.txt ] || { sleep 1; continue; }
    now=$(wc -l <$root/home/console.txt)
    [ "$now" -le "$seen" ] || sed -n "$((seen + 1)),$((now))p" $root/home/console.txt
    seen=$((now))
    [ $n != 20 ] || record run.txt sh -c "ps -axo user,pid,ppid,rss,etime,comm | grep -E '^USER|[V]irtualization|fartlek-spike'"
    grep -qE '^host: (FAILED|the guest ended)' $root/home/console.txt 2>/dev/null && break
    sleep 1
  done
  [ $n != 600 ] || echo "It did not end within 10 minutes." | tee -a "$results/run.txt"
  { printf '\nThe console:\n'; tr -d '\r' <$root/home/console.txt; } >>"$results/run.txt"
}

# Only what has the names of this spike. rm does not follow links.
remove() {
  trap - EXIT
  say "Removing what was made."
  launchctl bootout system/$label 2>/dev/null
  if exists Users $user; then pkill -9 -u $user; sleep 2; dscl . -delete /Users/$user; fi
  exists Groups $user && dscl . -delete /Groups/$user
  rm -rf /private/var/fartlek-spike-x64
  mkdir -p "$results"
  say "What is left, which should be nothing:"
  record run.txt sh -c "launchctl print system | grep $label; dscl . -list /Users | grep $user; dscl . -list /Groups | grep $user; ls -d $root 2>/dev/null; true"
  [ -z "${SUDO_USER:-}" ] || chown -R "$SUDO_USER" "$results"
  say "The result is in $results/run.txt."
}

step="${1:-}"
case "$step" in
  guest) guest ;;
  prepare) prepare ;;
  run) run ;;
  cleanup) need_root; remove ;;
  *) sed -n '2,3s/^# //p' "$0"; echo "Steps, in order: prepare, run. And cleanup, if run was cut off." ;;
esac
