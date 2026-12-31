#!/bin/bash
# Spike S-3: how a runner gets a desktop session on this Mac.
# Run without arguments for the steps. README.md says what each one does.
set -u

here="$(cd "$(dirname "$0")" && pwd)"
results="$here/results"
root=/private/var/fartlek-spike
label=tech.nickjones.fartlek-spike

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

# Sets $user and $uid to who the jobs run as.
need_user() {
  user="$1"
  [ -n "$user" ] || stop "say which user: sudo $0 $step <user> …"
  uid=$(id -u "$user" 2>/dev/null) || stop "there is no user $user."
  [ "$uid" -ge 501 ] || stop "$user is not somebody who can sign in."
}

# Whether UI tests may start without somebody typing an administrator's password at the screen.
needs_no_password() { automationmodetool 2>/dev/null | grep -q 'DOES NOT REQUIRE'; }

is_signed_in() { launchctl print "gui/$1" >/dev/null 2>&1; }

look() {
  mkdir -p "$results"
  record look.txt sw_vers
  record look.txt fdesetup status
  record look.txt xcodebuild -version
  record look.txt automationmodetool
  record look.txt DevToolsSecurity -status
  record look.txt defaults read /Library/Preferences/com.apple.loginwindow autoLoginUser
  record look.txt stat -f 'at the console: %Su' /dev/console
  say "Nothing was changed. This is in $results/look.txt."
}

# Puts what the jobs need where root alone can change it.
prepare() {
  mkdir -p $root/bin $root/plists "$results"; chmod 755 $root $root/bin $root/plists
  install -o root -g wheel -m 755 "$here/job.sh" $root/bin/
  rm -rf $root/project; cp -R "$here/project" $root/project
  chown -R root:wheel $root/project; chmod -R go+rX,go-w $root/project
  [ -d "$root/out-$uid" ] || install -d -o "$user" -m 700 "$root/out-$uid"
}

# begin <name> <mac, simulator or both>: has launchd run the job inside the user's desktop session.
begin() {
  local file="$root/plists/$label.$1.plist"
  printf '%s\n' '<?xml version="1.0" encoding="UTF-8"?>' \
    '<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">' \
    "<plist version=\"1.0\"><dict><key>Label</key><string>$label.$1</string><key>ProgramArguments</key><array>" \
    "<string>$root/bin/job.sh</string><string>$root/out-$uid</string><string>$1</string><string>$2</string>" \
    '</array><key>RunAtLoad</key><true/><key>ProcessType</key><string>Interactive</string></dict></plist>' >"$file"
  chmod 644 "$file"
  sudo -u "$user" rm -f "$root/out-$uid/$1.txt"
  record "$1.txt" launchctl bootstrap "gui/$uid" "$file"
}

# finish <name>: waits for the job, and takes what it wrote. The file is read as the user it belongs to.
finish() {
  for _ in $(seq 1 480); do
    sudo -u "$user" grep -q '^=== finished' "$root/out-$uid/$1.txt" 2>/dev/null && break
    sleep 5
  done
  record "$1.txt" launchctl print "gui/$uid/$label.$1"
  record "$1.txt" sudo -u "$user" cat "$root/out-$uid/$1.txt"
  launchctl print "gui/$uid/$label.$1" >/dev/null 2>&1 && record "$1.txt" launchctl bootout "gui/$uid/$label.$1"
}

run() {
  need_root; need_user "${1:-}"
  local condition="${2:-}" tests=mac wait=0
  case "$condition" in
    unlocked) tests=both ;;
    locked | switched) wait=60 ;;
    shared) ;;
    *) stop "say in which condition the desktop is: unlocked, locked, switched or shared." ;;
  esac
  is_signed_in "$uid" || stop "$user is not signed in at the screen. Sign in as $user, then run this again."
  if [ "$condition" != unlocked ] && ! needs_no_password; then
    stop "macOS wants a password before each UI test, and nobody can type one on a desktop that is $condition.
Run this first: sudo $0 automation"
  fi
  agree "This builds a small app and runs its UI test on the desktop of $user, which is $condition.
Do not touch the mouse or the keyboard meanwhile. If macOS asks for something, write down what."
  prepare
  record "$condition.txt" automationmodetool
  if [ $wait != 0 ]; then
    say "You have $wait seconds. Now make the desktop of $user be $condition, and leave it so for 5 minutes."
    sleep $wait
  fi
  begin "$condition" $tests
  finish "$condition"
  give_back
  say "What happened is in $results/$condition.txt."
}

two() {
  need_root; need_user "${1:-}"
  is_signed_in "$uid" || stop "$user is not signed in at the screen. Sign in as $user, then run this again."
  agree "This runs two UI tests at the same time on the desktop of $user."
  prepare
  begin two-a mac
  begin two-b mac
  finish two-a
  finish two-b
  give_back
}

# Writes down each change of who is at the console and of whether the user has a graphical domain.
watch() {
  need_root; need_user "${1:-}"
  local seconds="${2:-240}" last='' now from
  mkdir -p "$results"
  say "For $seconds seconds this writes down when $user signs in and out. Sign out as $user, wait 20 seconds, sign
in again. Then switch to another user and back. Run this over SSH or as another user, or it ends with the session."
  from=$(date +%s)
  while [ $(($(date +%s) - from)) -lt "$seconds" ]; do
    now="at the console: $(stat -f %Su /dev/console), graphical domain of $user: $(is_signed_in "$uid" && echo yes || echo no)"
    [ "$now" = "$last" ] || echo "$(date +%T) $now" | tee -a "$results/watch.txt"
    last="$now"
    sleep 1
  done
  give_back
}

automation() {
  need_root
  agree "This lets UI tests on this Mac run without asking for an administrator's password each time. It is a
setting of the whole Mac. A step called automation-off turns it off again."
  mkdir -p "$results"
  record automation.txt automationmodetool enable-automationmode-without-authentication
  record automation.txt automationmodetool
  give_back
}

automation_off() {
  need_root
  mkdir -p "$results"
  record automation.txt automationmodetool disable-automationmode-without-authentication
  record automation.txt automationmodetool
  give_back
}

cleanup() {
  need_root; need_user "${1:-}"
  agree "This stops the spike's services, and deletes $root and the directory fartlek-spike-work in the
home of $user."
  mkdir -p "$results"
  local name
  for name in unlocked locked switched shared two-a two-b; do
    launchctl print "gui/$uid/$label.$name" >/dev/null 2>&1 && record cleanup.txt launchctl bootout "gui/$uid/$label.$name"
  done
  # As the user, because what is in there is theirs.
  record cleanup.txt sudo -H -u "$user" sh -c 'rm -rf "$HOME/fartlek-spike-work"
    for device in $(xcrun simctl list devices | sed -n "s/^ *fartlek-spike (\([-0-9A-F]*\)).*/\1/p"); do
      xcrun simctl shutdown "$device" 2>/dev/null; xcrun simctl delete "$device"; done'
  # The one directory that the spike made, by its fixed name. rm does not follow links.
  record cleanup.txt rm -rf /private/var/fartlek-spike
  say "What is left, which should be nothing:"
  record cleanup.txt sh -c "launchctl print gui/$uid | grep fartlek-spike; ls -d /private/var/fartlek-spike 2>/dev/null; true"
  record cleanup.txt automationmodetool
  give_back
}

step="${1:-}"
[ $# = 0 ] || shift
case "$step" in
  look) look ;;
  run) run "$@" ;;
  two) two "$@" ;;
  watch) watch "$@" ;;
  automation) automation ;;
  automation-off) automation_off ;;
  cleanup) cleanup "$@" ;;
  *) sed -n '2,3s/^# //p' "$0"
    echo "Steps: look, run <user> <unlocked, locked, switched or shared>, automation, two <user>, watch <user>,"
    echo "automation-off, cleanup <user>" ;;
esac
