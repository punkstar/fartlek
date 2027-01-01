#!/bin/bash
# Spike S-4: whether a service of macOS can run Linux machines with nobody signed in.
# Run without arguments for the steps. README.md says what each one does.
set -u

here="$(cd "$(dirname "$0")" && pwd)"
results="$here/results"
build="$here/build"
root=/private/var/fartlek-spike
label=tech.nickjones.fartlek-spike.machine
daemons=/Library/LaunchDaemons
user=_fartlek-spike-vm
images=https://cloud-images.ubuntu.com/releases/noble/release-20261213/unpacked
base=https://cdimage.ubuntu.com/ubuntu-base/releases/noble/release

say() { printf '\n%s\n' "$*"; }
stop() { printf 'Stopped: %s\n' "$*" >&2; exit 1; }

agree() {
  say "$1"
  printf 'Type yes to go on: '
  local answer; read -r answer
  [ "$answer" = yes ] || stop "nothing was done."
}

# Runs a command, and writes down what it was, what it printed and how it ended.
record() {
  local file="$1" status; shift
  { printf '\n$ %s\n' "$*"; "$@" 2>&1; status=$?; echo "[exit $status]"; } | tee -a "$results/$file"
}

need_root() { [ "$(id -u)" = 0 ] || stop "this step needs sudo: sudo $0 $step"; }
exists() { dscl . -read "/$1/$2" >/dev/null 2>&1; }
give_back() { [ -z "${SUDO_USER:-}" ] || chown -R "$SUDO_USER" "$results"; }

free_id() {
  local taken n
  taken=" $( (dscl . -list /Users UniqueID; dscl . -list /Groups PrimaryGroupID) | awk '{print $2}' | tr '\n' ' ')"
  for ((n = 499; n >= 450; n--)); do
    case "$taken" in *" $n "*) ;; *) echo "$n"; return ;; esac
  done
  stop "no free id between 450 and 499."
}

# service <name> <directory of its property list> <program and arguments…>
service() {
  local file="$2/$label.$1.plist" name="$1" arg; shift 2
  {
    echo '<?xml version="1.0" encoding="UTF-8"?>'
    echo '<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">'
    echo "<plist version=\"1.0\"><dict><key>Label</key><string>$label.$name</string><key>UserName</key><string>$user</string>"
    echo "<key>StandardOutPath</key><string>$root/home/$name.txt</string><key>StandardErrorPath</key><string>$root/home/$name.txt</string>"
    echo '<key>ProgramArguments</key><array>'
    for arg in "$@"; do echo "<string>$arg</string>"; done
    echo '</array><key>RunAtLoad</key><true/></dict></plist>'
  } >"$file"
  chown root:wheel "$file"; chmod 644 "$file"
  plutil -lint "$file" >/dev/null || stop "$file is not a valid property list."
  [ "${load:-yes}" = no ] || record services.txt launchctl bootstrap system "$file"
}

# wait_for <name of the service> <text> <seconds>
wait_for() {
  local _
  for _ in $(seq "$3"); do
    grep -qE "$2|FAILED|guest: ready" "$root/home/$1.txt" 2>/dev/null && return
    sleep 1
  done
  echo "Nothing like '$2' after $3 seconds." | tee -a "$results/setup.txt"
}

processes() { ps -axo user,pid,ppid,rss,etime,comm | grep -E '^USER|[V]irtualization|fartlek-spike'; }

# What each of the machine's processes holds in memory, as macOS counts it.
held() {
  local pid
  processes
  for pid in $(ps -axo pid,user,comm | awk -v u="$user" '$2 == u || /[V]irtualization.VirtualMachine/ {print $1}'); do
    footprint -p "$pid" 2>&1 | grep -E 'Footprint:|error' | head -1
  done
}

look() {
  mkdir -p "$results"
  record look.txt sw_vers
  record look.txt sysctl -n machdep.cpu.brand_string hw.ncpu hw.memsize kern.hv_support
  record look.txt fdesetup status
  record look.txt df -h /
  record look.txt processes
  say "Nothing was changed. This is in $results/look.txt."
}

# fetch <address> <file> <its SHA-256>
fetch() {
  [ -f "$build/$2" ] || curl -fL --progress-bar -o "$build/$2" "$1/$2" || stop "$2 could not be downloaded."
  echo "$3  $build/$2" | shasum -a 256 -c - || stop "$2 is not the file it should be. Delete it and try again."
}

prepare() {
  [ "$(id -u)" != 0 ] || stop "this step is run without sudo."
  mkdir -p "$results" "$build/extra"
  fetch $images ubuntu-24.04-server-cloudimg-arm64-vmlinuz-generic 73d8d133e8992c398b0295ee4f2398f589a746e4ec6afad5407ae5b8e556865c
  fetch $base ubuntu-base-24.04.5-base-arm64.tar.gz a91d5a93010193712d346d761372b7c9db6dfcf093893161c64ca107f05914f2
  gunzip -c "$build/ubuntu-24.04-server-cloudimg-arm64-vmlinuz-generic" >"$build/kernel" || stop "the kernel could not be unpacked."
  install -m 755 "$here/guest.sh" "$build/extra/init"
  # The archive goes from one format into the other. Nothing of it is unpacked here.
  tar -C "$build/extra" --format newc -cf "$build/initrd" "@$build/ubuntu-base-24.04.5-base-arm64.tar.gz" init \
    || stop "the guest's files could not be packed."
  record prepare.txt swiftc -O -swift-version 5 -o "$build/machine" "$here/machine.swift"
  record prepare.txt codesign --force --options runtime --sign - --entitlements "$here/machine.entitlements" "$build/machine"
  [ -x "$build/machine" ] || stop "the program was not built. $results/prepare.txt says why."
  say "Next: sudo $0 setup"
}

setup() {
  need_root
  local volume="${1:-}" id machine kernel initrd mac
  [ -x "$build/machine" ] || stop "run '$0 prepare' first."
  if exists Users $user || [ -e $root ]; then stop "there is something left of an earlier run. Run: sudo $0 cleanup"; fi
  [ -z "$volume" ] || [ -d "$volume" ] || stop "there is no $volume."
  agree "This creates the hidden user $user, the directory $root${volume:+, the directory $volume/fartlek-spike}
and services whose names start with $label. It runs Linux machines with 2 processors and 2 GB for about
4 minutes. 'sudo $0 cleanup' removes all of it."
  mkdir -p "$results"
  id=$(free_id) || exit 1
  record setup.txt dscl . -create /Groups/$user
  record setup.txt dscl . -create /Groups/$user PrimaryGroupID "$id"
  record setup.txt dscl . -create /Groups/$user Password '*'
  record setup.txt dscl . -create /Users/$user
  record setup.txt dscl . -create /Users/$user UniqueID "$id"
  record setup.txt dscl . -create /Users/$user PrimaryGroupID "$id"
  record setup.txt dscl . -create /Users/$user RealName "Fartlek spike machine"
  record setup.txt dscl . -create /Users/$user NFSHomeDirectory $root/home
  record setup.txt dscl . -create /Users/$user UserShell /usr/bin/false
  record setup.txt dscl . -create /Users/$user Password '*'
  record setup.txt dscl . -create /Users/$user IsHidden 1
  mkdir -p $root/bin $root/plists; chmod 755 $root $root/bin $root/plists
  install -d -o "$id" -g "$id" -m 700 $root/home
  install -o root -g wheel -m 755 "$build/machine" $root/bin/machine
  install -o root -g wheel -m 644 "$build/kernel" "$build/initrd" $root/bin/
  dd if=/dev/zero of=$root/bin/disk bs=1 count=0 seek=1073741824 2>/dev/null
  printf 'from-clone' | dd of=$root/bin/disk conv=notrunc 2>/dev/null
  chmod 644 $root/bin/disk
  machine=$root/bin/machine; kernel=$root/bin/kernel; initrd=$root/bin/initrd
  mac=$(ipconfig getifaddr en0 || ipconfig getifaddr en1)
  # Somewhere that answers on this Mac, so that "did not reach" means something.
  record setup.txt sh -c "nc -z -G 2 ${mac:-127.0.0.1} 22; echo 'port 22 of this Mac, asked from this Mac'"

  say "1 of 5. By hand, as the person who runs this, for comparison:"
  sudo -u "${SUDO_USER:-root}" "$machine" --kernel $kernel --initrd $initrd >$results/by-hand.txt 2>&1 &
  sleep 12; pkill -f "$machine --kernel" ; wait 2>/dev/null
  cat "$results/by-hand.txt"

  say "2 of 5. As a service, under the hidden user. It measures the disk, the network and the memory:"
  measure setup.txt

  say "3 of 5. What is left when the service is killed:"
  record setup.txt launchctl kill SIGKILL system/$label.measure
  sleep 3; record setup.txt processes
  launchctl bootout system/$label.measure 2>/dev/null

  say "4 of 5. A machine that takes all it can, beside work of the Mac's own:"
  work >/dev/null 2>&1 # The first time is slower, whatever else runs.
  record setup.txt work
  service load $root/plists $machine --kernel $kernel --initrd $initrd --do load
  wait_for load 'guest: ready' 60
  record setup.txt work
  record setup.txt held
  record setup.txt launchctl bootout system/$label.load

  say "5 of 5. Its disk on the external volume:"
  if [ -n "$volume" ]; then outside setup.txt "$volume"; else echo "Left out: no volume was named." | tee -a "$results/setup.txt"; fi

  # Not started now. launchd finds it here when the Mac starts.
  load=no service boot $daemons $machine --kernel $kernel --initrd $initrd
  give_back
  say "Done. A machine now starts with the Mac. Next: restart, leave the Mac at its login window for 3 minutes,
sign in, and run: sudo $0 after-restart"
}

# measure <file to write to>: one machine as a service, with a disk and a network.
measure() {
  local mac
  mac=$(ipconfig getifaddr en0 || ipconfig getifaddr en1)
  rm -f $root/home/disk $root/home/measure.txt
  sudo -u $user cp -c $root/bin/disk $root/home/disk || echo "the disk could not be cloned" | tee -a "$results/$1"
  service measure $root/plists $root/bin/machine --kernel $root/bin/kernel --initrd $root/bin/initrd \
    --do measure --disk $root/home/disk --network --hosts "${mac:-127.0.0.1}/22"
  wait_for measure 'memory: taking' 60; record "$1" held
  wait_for measure 'memory: taken' 30; sleep 3; record "$1" held
  wait_for measure 'memory: given back' 40; sleep 8; record "$1" held
  record "$1" cat $root/home/measure.txt
}

# outside <file to write to> <volume>: one machine with its disk on the external volume.
outside() {
  local id; id=$(id -u $user)
  [ "$(stat -f %Sd "$2")" != "$(stat -f %Sd /Volumes)" ] || stop "$2 is not a mounted volume."
  rm -f $root/home/external.txt
  echo "$2/fartlek-spike" >$root/volume
  record "$1" install -d -o "$id" -g "$id" -m 700 "$2/fartlek-spike"
  record "$1" cp "$root/bin/disk" "$2/fartlek-spike/disk"
  record "$1" cp -c "$2/fartlek-spike/disk" "$2/fartlek-spike/clone"
  chown "$id:$id" "$2/fartlek-spike/clone"
  service external $root/plists $root/bin/machine --kernel $root/bin/kernel --initrd $root/bin/initrd --do disk --disk "$2/fartlek-spike/clone"
  wait_for external 'disk: wrote' 30
  record "$1" cat $root/home/external.txt
  record "$1" launchctl bootout system/$label.external
}

# Measures again, beside the machine that starts with the Mac. The program stays the one that is there,
# so that what was allowed for it still holds.
again() {
  need_root
  exists Users $user || stop "run 'sudo $0 setup' first."
  [ -z "${1:-}" ] || [ -d "$1" ] || stop "there is no $1."
  agree "This runs one more Linux machine for about a minute${1:+, and one with its disk in $1/fartlek-spike}."
  install -o root -g wheel -m 644 "$build/initrd" $root/bin/initrd
  measure again.txt
  record again.txt launchctl bootout system/$label.measure
  [ -z "${1:-}" ] || outside again.txt "$1"
  give_back
  say "This is in $results/again.txt."
}

# A piece of work of the Mac's own, and how long it takes.
work() { /usr/bin/time -p sh -c 'for n in 1 2 3; do swiftc -O -swift-version 5 -o /private/var/fartlek-spike/work "$0/machine.swift" || exit; done' "$here"; }

after_restart() {
  need_root
  exists Users $user || stop "run 'sudo $0 setup' first."
  local booted made
  booted=$(sysctl -n kern.boottime | sed 's/^{ sec = \([0-9]*\).*/\1/')
  made=$(stat -f %m $root/bin)
  [ "$booted" -gt "$made" ] || stop "this Mac has not been restarted since 'setup'."
  record after-restart.txt date
  record after-restart.txt sysctl kern.boottime
  record after-restart.txt sh -c 'last | head -6'
  record after-restart.txt launchctl print system/$label.boot
  record after-restart.txt held
  record after-restart.txt cat $root/home/boot.txt
  give_back
  say "The machine goes on running. To see whether it lasts, run this again tomorrow. Otherwise: sudo $0 cleanup"
}

cleanup() {
  need_root
  agree "This stops the spike's services and deletes the user $user, $root, and the
directory fartlek-spike on the external volume if setup was given one."
  mkdir -p "$results"
  local name volume
  for name in measure load external boot; do
    launchctl print "system/$label.$name" >/dev/null 2>&1 && record cleanup.txt launchctl bootout "system/$label.$name"
  done
  record cleanup.txt rm -f "$daemons/$label.boot.plist"
  exists Users $user && pkill -9 -u $user
  sleep 2
  volume=$(cat $root/volume 2>/dev/null)
  case "$volume" in
    /Volumes/*/fartlek-spike) record cleanup.txt rm -f "$volume/disk" "$volume/clone"; record cleanup.txt rmdir "$volume" ;;
  esac
  exists Users $user && record cleanup.txt dscl . -delete /Users/$user
  exists Groups $user && record cleanup.txt dscl . -delete /Groups/$user
  # The one directory that the spike made, by its fixed name. rm does not follow links.
  record cleanup.txt rm -rf /private/var/fartlek-spike
  say "What is left, which should be nothing:"
  record cleanup.txt sh -c "launchctl print system | grep fartlek-spike; ls $daemons | grep fartlek-spike; dscl . -list /Users | grep fartlek-spike; dscl . -list /Groups | grep fartlek-spike; ls -d /private/var/fartlek-spike /Volumes/*/fartlek-spike 2>/dev/null; true"
  give_back
}

step="${1:-}"
case "$step" in
  look) look ;;
  prepare) prepare ;;
  setup) setup "${2:-}" ;;
  again) again "${2:-}" ;;
  after-restart) after_restart ;;
  cleanup) cleanup ;;
  *) sed -n '2,3s/^# //p' "$0"; echo "Steps, in order: look, prepare, setup, after-restart, cleanup" ;;
esac
