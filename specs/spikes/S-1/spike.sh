#!/bin/bash
# Spike S-1: how a runner's service and its account should be set up on this Mac.
# Run without arguments for the steps. README.md says what each one does.
set -u

here="$(cd "$(dirname "$0")" && pwd)"
results="$here/results"
root=/private/var/fartlek-spike
label=tech.nickjones.fartlek-spike
daemons=/Library/LaunchDaemons
user_a=_fartlek-spike-a
user_b=_fartlek-spike-b
group=_fartlek-spike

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
uid_of() { dscl . -read "/Users/$1" UniqueID 2>/dev/null | awk '{print $2}'; }

# The highest number between $1 and $2 that no user and no group has.
free_id() {
  local taken n
  taken=" $( (dscl . -list /Users UniqueID; dscl . -list /Groups PrimaryGroupID) | awk '{print $2}' | tr '\n' ' ')"
  for ((n = $2; n >= $1; n--)); do
    case "$taken" in *" $n "*) ;; *) echo "$n"; return ;; esac
  done
  stop "no free id between $1 and $2."
}

# plist <file> <label> <user> <extra keys> <program and arguments…>
plist() {
  local file="$1" name="$2" user="$3" extra="$4" arg; shift 4
  {
    echo '<?xml version="1.0" encoding="UTF-8"?>'
    echo '<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">'
    echo "<plist version=\"1.0\"><dict><key>Label</key><string>$name</string>"
    [ -z "$user" ] || echo "<key>UserName</key><string>$user</string>"
    echo '<key>ProgramArguments</key><array>'
    for arg in "$@"; do echo "<string>$arg</string>"; done
    echo "</array><key>RunAtLoad</key><true/>$extra</dict></plist>"
  } >"$file"
  chown root:wheel "$file"; chmod 644 "$file"
  plutil -lint "$file" >/dev/null || stop "$file is not a valid property list."
}

interactive='<key>ProcessType</key><string>Interactive</string><key>SessionCreate</key><true/>'

look() {
  mkdir -p "$results"
  record look.txt sw_vers
  record look.txt uname -a
  record look.txt fdesetup status
  record look.txt xcode-select -p
  record look.txt xcodebuild -version
  record look.txt ls -ld /opt/homebrew /usr/local/Homebrew
  record look.txt dscl . -list /Users UniqueID
  record look.txt dscl . -list /Groups PrimaryGroupID
  record look.txt sh -c 'launchctl list | grep -i "actions.runner"; ls /Library/LaunchDaemons "$HOME/Library/LaunchAgents"'
  say "Nothing was changed. This is in $results/look.txt."
}

setup() {
  need_root
  if exists Users $user_a || exists Users $user_b || [ -e $root ]; then
    stop "there is something left of an earlier run. Run: sudo $0 cleanup"
  fi
  agree "This creates two hidden users ($user_a, $user_b), a group ($group), the directory $root and
services whose names start with $label. 'sudo $0 cleanup' removes all of it."
  mkdir -p "$results"
  local id_a id_b id
  id=$(free_id 400 499) || exit 1
  record setup.txt dscl . -create /Groups/$group
  record setup.txt dscl . -create /Groups/$group PrimaryGroupID "$id"
  record setup.txt dscl . -create /Groups/$group Password '*'

  say "User A, with dscl:"
  id_a=$(free_id 400 499) || exit 1
  record setup.txt dscl . -create /Users/$user_a
  record setup.txt dscl . -create /Users/$user_a UniqueID "$id_a"
  record setup.txt dscl . -create /Users/$user_a PrimaryGroupID "$id"
  record setup.txt dscl . -create /Users/$user_a RealName "Fartlek spike A"
  record setup.txt dscl . -create /Users/$user_a NFSHomeDirectory $root/home-a
  record setup.txt dscl . -create /Users/$user_a UserShell /bin/zsh
  record setup.txt dscl . -create /Users/$user_a Password '*'
  record setup.txt dscl . -create /Users/$user_a IsHidden 1

  say "User B, with sysadminctl, as a role account:"
  id_b=$(free_id 450 499) || exit 1
  record setup.txt sysadminctl -addUser $user_b -fullName "Fartlek spike B" -UID "$id_b" -GID "$id" \
    -shell /bin/zsh -home $root/home-b -roleAccount

  local user
  mkdir -p $root/bin $root/plists; chmod 755 $root $root/bin $root/plists
  install -o root -g wheel -m 755 "$here"/probe.sh "$here"/dies.sh "$here"/stops.sh "$here"/jobs.sh $root/bin/
  for user in a b; do
    exists Users "_fartlek-spike-$user" || { say "User $user was not created. Going on without it."; continue; }
    # Both directories are made in one that only root can change.
    install -d -o "_fartlek-spike-$user" -g $group -m 700 "$root/home-$user" "$root/out-$user"
    record setup.txt dscl . -read "/Users/_fartlek-spike-$user"
    record setup.txt id "_fartlek-spike-$user"
  done

  say "Services in the system domain, which name their user:"
  service boot-plain $daemons a ''
  service boot-interactive $daemons a "$interactive"
  service boot-user-b $daemons b ''
  say "The same, with its property list where launchd does not look at boot (question 7):"
  service by-hand $root/plists a ''

  say "The user's own domain and the graphical one, for a user who never signed in (question 4):"
  id_a=$(uid_of $user_a)
  plist $root/plists/$label.user-domain.plist $label.user-domain "" '' $root/bin/probe.sh $root/out-a user-domain
  record setup.txt launchctl bootstrap "user/$id_a" $root/plists/$label.user-domain.plist
  record setup.txt launchctl print "user/$id_a/$label.user-domain"
  plist $root/plists/$label.gui-domain.plist $label.gui-domain "" '' $root/bin/probe.sh $root/out-a gui-domain
  record setup.txt launchctl bootstrap "gui/$id_a" $root/plists/$label.gui-domain.plist

  sleep 5
  collect setup
  say "Next: sudo $0 dying"
}

# service <name> <directory of its property list> <a or b> <extra keys>
service() {
  exists Users "_fartlek-spike-$3" || return 0
  plist "$2/$label.$1.plist" "$label.$1" "_fartlek-spike-$3" "$4" $root/bin/probe.sh "$root/out-$3" "$1"
  record setup.txt launchctl bootstrap system "$2/$label.$1.plist"
}

# Copies what the services wrote, as it is now.
collect() {
  local to="$results/$1-services.txt" name file
  : >"$to"
  for name in boot-plain boot-interactive boot-user-b by-hand; do
    { echo; echo "##### launchctl print system/$label.$name"; launchctl print "system/$label.$name" 2>&1; } >>"$to"
  done
  for file in $root/out-a/*.txt $root/out-b/*.txt; do
    [ -f "$file" ] && [ ! -L "$file" ] || continue
    { echo; echo "##### $file"; cat "$file"; } >>"$to"
  done
  [ -z "${SUDO_USER:-}" ] || chown -R "$SUDO_USER" "$results"
  say "What the services wrote is in $to."
}

dying() {
  need_root
  exists Users $user_a || stop "run 'sudo $0 setup' first."
  agree "This runs one service that keeps failing, for 90 seconds, and stops one that does not want to stop."
  local keep='<key>KeepAlive</key><true/>' from
  plist $root/plists/$label.dies.plist $label.dies $user_a "$keep" $root/bin/dies.sh $root/out-a
  record dying.txt launchctl bootstrap system $root/plists/$label.dies.plist
  sleep 90
  record dying.txt launchctl print system/$label.dies
  record dying.txt launchctl bootout system/$label.dies
  record dying.txt cat $root/out-a/dies.txt

  plist $root/plists/$label.stops.plist $label.stops $user_a '<key>ExitTimeOut</key><integer>30</integer>' $root/bin/stops.sh $root/out-a
  record dying.txt launchctl bootstrap system $root/plists/$label.stops.plist
  sleep 5
  from=$(date +%s)
  record dying.txt launchctl bootout system/$label.stops
  for _ in $(seq 1 45); do pgrep -u $user_a -f stops.sh >/dev/null || break; sleep 1; done
  echo "Gone $(($(date +%s) - from)) seconds after it was told to stop, or still there after 45." | tee -a "$results/dying.txt"
  record dying.txt cat $root/out-a/stops.txt
  record dying.txt pgrep -lu $user_a
  collect dying
  say "Next: sudo $0 jobs"
}

jobs() {
  need_root
  exists Users $user_a || stop "run 'sudo $0 setup' first."
  agree "This builds a small project, boots an iOS simulator and signs a file, twice, as $user_a.
It can take 20 minutes."
  local name extra
  for name in plain interactive; do
    extra=''; [ $name = plain ] || extra="$interactive"
    plist $root/plists/$label.jobs-$name.plist $label.jobs-$name $user_a "$extra" $root/bin/jobs.sh $root/out-a $name
    record jobs.txt launchctl bootstrap system $root/plists/$label.jobs-$name.plist
    for _ in $(seq 1 120); do
      grep -q '^=== finished' "$root/out-a/jobs-$name.txt" 2>/dev/null && break
      sleep 5
    done
    record jobs.txt cat "$root/out-a/jobs-$name.txt"
    record jobs.txt launchctl bootout system/$label.jobs-$name
  done
  collect jobs
  say "Next: restart this Mac, leave it at the login window for 3 minutes, sign in, and run: sudo $0 after-restart"
}

after_restart() {
  need_root
  exists Users $user_a || stop "run 'sudo $0 setup' first."
  local booted made
  booted=$(sysctl -n kern.boottime | sed 's/^{ sec = \([0-9]*\).*/\1/')
  made=$(stat -f %m $root/bin)
  [ "$booted" -gt "$made" ] || stop "this Mac has not been restarted since 'setup'. Restart it, wait 3 minutes at the
login window, sign in, and run this again."
  record after-restart.txt sysctl kern.boottime
  record after-restart.txt sh -c 'last | head -8'
  record after-restart.txt dscl . -read /Users/$user_a
  record after-restart.txt dscl . -read /Users/$user_b
  collect after-restart
  say "Look at the login window too: were the two users shown there? Note it in $results/after-restart.txt.
Next: sudo $0 cleanup"
}

cleanup() {
  need_root
  agree "This stops the spike's services and deletes its users, its group and $root."
  mkdir -p "$results"
  local name file user id
  for name in boot-plain boot-interactive boot-user-b by-hand dies stops jobs-plain jobs-interactive; do
    launchctl print "system/$label.$name" >/dev/null 2>&1 && record cleanup.txt launchctl bootout "system/$label.$name"
  done
  id=$(uid_of $user_a)
  if [ -n "$id" ]; then
    launchctl print "user/$id/$label.user-domain" >/dev/null 2>&1 && record cleanup.txt launchctl bootout "user/$id/$label.user-domain"
  fi
  for file in "$daemons/$label".*.plist; do
    [ -f "$file" ] && record cleanup.txt rm -f "$file"
  done
  for user in $user_a $user_b; do
    exists Users $user && pkill -9 -u $user
  done
  sleep 1
  exists Users $user_b && record cleanup.txt sysadminctl -deleteUser $user_b -keepHome
  for user in $user_a $user_b; do
    exists Users $user && record cleanup.txt dscl . -delete /Users/$user
  done
  exists Groups $group && record cleanup.txt dscl . -delete /Groups/$group
  # The one directory that the spike made, by its fixed name. rm does not follow links.
  record cleanup.txt rm -rf /private/var/fartlek-spike

  say "What is left, which should be nothing:"
  record cleanup.txt sh -c "launchctl print system | grep fartlek-spike; ls $daemons | grep fartlek-spike; dscl . -list /Users | grep fartlek-spike; dscl . -list /Groups | grep fartlek-spike; ls -d /private/var/fartlek-spike 2>/dev/null; true"
  [ -z "${SUDO_USER:-}" ] || chown -R "$SUDO_USER" "$results"
}

step="${1:-}"
case "$step" in
  look) look ;;
  setup) setup ;;
  dying) dying ;;
  jobs) jobs ;;
  after-restart) after_restart ;;
  cleanup) cleanup ;;
  *) sed -n '2,3s/^# //p' "$0"; echo "Steps, in order: look, setup, dying, jobs, after-restart, cleanup" ;;
esac
