#!/bin/bash
# Spike S-2: whether runners can work on this Mac's external disk, and what that takes.
# Run without arguments for the steps. README.md says what each one does.
set -u

here="$(cd "$(dirname "$0")" && pwd)"
results="$here/results"
name=fartlek-spike
root=/private/var/fartlek-spike
programs="/Library/Application Support/fartlek-spike"
probe="$programs/probe"
label=tech.nickjones.fartlek-spike
daemons=/Library/LaunchDaemons
setting=/Library/Preferences/SystemConfiguration/autodiskmount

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
give_back() { [ -z "${SUDO_USER:-}" ] || chown -R "$SUDO_USER" "$results"; }

# field <key> <disk, volume or path>: one thing that diskutil says about it.
field() { diskutil info -plist "$2" 2>/dev/null | plutil -extract "$1" raw -o - - 2>/dev/null; }

# Sets what `setup` wrote down. Only root can change those files.
need_setup() {
  [ -f $root/user ] || stop "run 'sudo $0 setup <disk> <user>' first."
  volume=$(cat $root/volume); user=$(cat $root/user)
  at=$(field MountPoint "$volume")
  [ -n "$at" ] || stop "the volume $name is not mounted. Mount it: diskutil mount $volume"
}

look() {
  local disk="${1:-}"
  [ -d "$disk" ] || stop "say where the external disk is mounted: $0 look /Volumes/<name>"
  mkdir -p "$results"
  record look.txt sw_vers
  record look.txt fdesetup status
  record look.txt diskutil list
  record look.txt diskutil info "$disk"
  record look.txt mount
  record look.txt ls -lden /Volumes "$disk"
  record look.txt defaults read $setting
  record look.txt cat /etc/fstab
  say "Nothing was changed. This is in $results/look.txt."
}

# Stops a service of the spike's, and deletes its property list.
end() {
  launchctl bootout "system/$label.$1" 2>/dev/null
  rm -f "${daemons:?}/${label:?}.${1:?}.plist"
}

# service <name> <user> <arguments of the probe…>
service() {
  local what="$label.$1" file="$daemons/$label.$1.plist" out="$root/$1.txt" who="$2" arg
  end "$1"; shift 2
  install -o "$who" -m 600 /dev/null "$out"
  {
    echo '<?xml version="1.0" encoding="UTF-8"?>'
    echo '<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">'
    echo "<plist version=\"1.0\"><dict><key>Label</key><string>$what</string>"
    echo "<key>UserName</key><string>$who</string><key>ProgramArguments</key><array><string>$probe</string>"
    for arg in "$@"; do echo "<string>$arg</string>"; done
    echo "</array><key>StandardOutPath</key><string>$out</string><key>StandardErrorPath</key><string>$out</string>"
    echo "<key>RunAtLoad</key><true/><key>SessionCreate</key><true/></dict></plist>"
  } >"$file"
  chmod 644 "$file"
  plutil -lint "$file" >/dev/null || stop "$file is not a valid property list."
  launchctl bootstrap system "$file" || echo "launchd refused $what"
}

# use <file for the results>: has a service of root's and one of the user's use the volume.
use() {
  local who one
  for who in root "$user"; do
    one=user; [ "$who" != root ] || one=root
    service "$one" "$who" "$at/$one"
    for _ in $(seq 1 30); do grep -q '^finished' "$root/$one.txt" && break; sleep 1; done
    say "A service of $who:"
    record "$1" cat "$root/$one.txt"
    end "$one"
  done
  # What the privacy system decided, and which program it held responsible.
  record "$1" sh -c "log show --last 1m --style compact --predicate 'subsystem == \"com.apple.TCC\"' |
    grep -i 'fartlek-spike\|RemovableVolumes\|SystemPolicyAllFiles' | tail -40"
  give_back
}

# build <word> <file for the results>: the word makes one build differ from another.
build() {
  clang -DBUILD="\"$1\"" -Wall -o "$root/probe-$1" $root/probe.c || stop "clang could not build the probe."
  # As an upgrade of Fartlek does it: another file, with the same name.
  install -o root -g wheel -m 755 "$root/probe-$1" "$probe.new" && mv -f "$probe.new" "$probe"
  record "$2" codesign -dvv -r- "$probe"
}

setup() {
  need_root
  local disk="${1:-}" container
  user="${2:-}"
  [ -d "$disk" ] && [ -n "$user" ] || stop "sudo $0 setup /Volumes/<name> <user that the runners run as>"
  id "$user" >/dev/null 2>&1 || stop "there is no user $user."
  if [ -e $root ] || [ -e "/Volumes/$name" ]; then
    stop "there is something left of an earlier run. Run: sudo $0 cleanup"
  fi
  container=$(field APFSContainerReference "$disk")
  [ -n "$container" ] || stop "$disk is not APFS, so no volume can be added beside it."
  [ "$(field Internal "$disk")" != true ] || stop "$disk is on a disk inside this Mac."
  agree "This adds an empty volume called $name to the disk that $disk is on ($container). It formats nothing,
and $disk and what is on it stay as they are. It also makes $root and
$programs, and starts small services whose names start with $label.
'sudo $0 cleanup' removes all of it."
  mkdir -p "$results" $root "$programs"; chmod 755 $root "$programs"
  install -o root -m 644 "$here/probe.c" $root/probe.c
  record setup.txt diskutil apfs addVolume "$container" APFS $name
  volume=$(field VolumeUUID "/Volumes/$name")
  [ -n "$volume" ] || stop "the volume was not added. Run: sudo $0 cleanup"
  echo "$volume" >$root/volume; echo "$user" >$root/user
  at="/Volumes/$name"

  say "Whose a new volume is, and turning ownership on (questions 10 and 11):"
  record setup.txt diskutil info "$at"
  # As root, because macOS tells everybody else that what belongs to nobody in particular is theirs.
  record setup.txt ls -lden "$disk" "$at"
  record setup.txt diskutil enableOwnership "$at"
  record setup.txt sh -c "mount | grep $name"
  record setup.txt ls -lden "$at"
  install -d -o root -g wheel -m 755 "$at/root"
  install -d -o "$user" -m 700 "$at/user"
  record setup.txt ls -len "$at"
  record setup.txt sudo -u daemon ls "$at/user"

  say "Whether that lasts, and what a directory in the volume's place does (questions 12 and 13):"
  record setup.txt diskutil unmount "$at"
  record setup.txt mkdir "$at"
  record setup.txt diskutil mount "$volume"
  record setup.txt sh -c "mount | grep $name; ls -la /Volumes"
  record setup.txt diskutil unmount "$volume"
  record setup.txt rmdir "/Volumes/$name"
  record setup.txt diskutil mount "$volume"
  record setup.txt sh -c "mount | grep $name"
  need_setup

  build first setup.txt
  use setup.txt
  say "Does it say 'works' everywhere above? Then nothing has to be allowed. Go on with: sudo $0 restart

Does it say 'Operation not permitted' somewhere? Then allow the probe:
  1. Open System Settings, Privacy & Security, Full Disk Access.
  2. Press +, then Command-Shift-G, and paste: $probe
  3. Make sure that its switch is on.
Then run: sudo $0 again"
}

again() {
  need_root; need_setup
  use again.txt
  say "Next, the same with another build of the probe in its place: sudo $0 rebuild"
}

rebuild() {
  need_root; need_setup
  build second rebuild.txt
  use rebuild.txt
  say "If this was refused and the step before was not, each new version of Fartlek has to be allowed again.
Next: sudo $0 restart"
}

restart() {
  need_root; need_setup
  agree "This has macOS mount external disks without anybody signing in. That is a setting of the whole Mac, which
your runners will need, and 'cleanup' puts it back as it was.
Then the Mac RESTARTS, and jobs that are running are lost. If FileVault is on, you are asked for your name and
password first, so that the Mac comes back to its login window by itself."
  [ -f $root/setting ] ||
    { defaults read $setting AutomountDisksWithoutUserLogin 2>/dev/null || echo absent; } >$root/setting
  record restart.txt defaults read $setting
  record restart.txt defaults write $setting AutomountDisksWithoutUserLogin -bool true
  # For ten minutes from boot, each writes down when the volume is there.
  service wait-root root "$at/root" 600
  service wait-user "$user" "$at/user" 600
  date +%s >$root/restarted
  give_back
  say "After the restart, leave the Mac at its login window for 3 minutes. Then sign in and run:
sudo $0 after-restart"
  sync
  if fdesetup isactive >/dev/null; then fdesetup authrestart; else shutdown -r now; fi
}

after_restart() {
  need_root
  local booted one
  booted=$(sysctl -n kern.boottime | sed 's/^{ sec = \([0-9]*\).*/\1/')
  [ -f $root/restarted ] && [ "$booted" -gt "$(cat $root/restarted)" ] ||
    stop "this Mac has not been restarted since 'restart'."
  record after-restart.txt sh -c 'sysctl kern.boottime; date; last | head -8'
  for one in root user; do
    say "When the volume was there, for the service of $one:"
    record after-restart.txt cat "$root/wait-$one.txt"
  done
  record after-restart.txt mount
  record after-restart.txt defaults read $setting
  give_back
  say "Next: sudo $0 cleanup"
}

cleanup() {
  need_root
  agree "This stops the spike's services, deletes the volume $name that 'setup' added, $root
and $programs, and puts the setting for external disks back as it was."
  mkdir -p "$results"
  local one volume
  for one in root user wait-root wait-user; do end "$one"; done
  if [ -f $root/setting ]; then
    case "$(cat $root/setting)" in
      absent) record cleanup.txt defaults delete $setting AutomountDisksWithoutUserLogin ;;
      0) record cleanup.txt defaults write $setting AutomountDisksWithoutUserLogin -bool false ;;
    esac
  fi
  if [ -f $root/volume ]; then
    volume=$(cat $root/volume)
    # By the identity that was written down, and only if it still has the spike's name.
    if [ -n "$volume" ] && [ "$(field VolumeName "$volume")" = $name ]; then
      record cleanup.txt diskutil apfs deleteVolume "$volume"
      [ -z "$(field VolumeName "$volume")" ] ||
        stop "the volume could not be deleted. Close what uses it, then run this again."
    fi
  fi
  # The two directories that the spike made, by their fixed names. rm does not follow links.
  record cleanup.txt rm -rf /private/var/fartlek-spike "/Library/Application Support/fartlek-spike"
  say "What is left, which should be nothing:"
  record cleanup.txt sh -c "launchctl print system | grep fartlek-spike; ls $daemons | grep fartlek-spike
    diskutil list | grep fartlek-spike; ls -d /private/var/fartlek-spike /Volumes/$name 2>/dev/null; true"
  give_back
  say "If you allowed the probe in System Settings, select it in Full Disk Access there and press the minus."
}

step="${1:-}"
[ $# = 0 ] || shift
case "$step" in
  look) look "$@" ;;
  setup) setup "$@" ;;
  again) again ;;
  rebuild) rebuild ;;
  restart) restart ;;
  after-restart) after_restart ;;
  cleanup) cleanup ;;
  *) sed -n '2,3s/^# //p' "$0"
    echo "Steps: look <disk>, setup <disk> <user>, again, rebuild, restart, after-restart, cleanup" ;;
esac
