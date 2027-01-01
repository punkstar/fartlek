#!/bin/bash
# Looks at a Linux runner from the Mac while its job runs: who runs the machine, and what that user can read
# (LNX-27). It changes nothing. Usage: sudo on-the-mac.sh <runner> [<directory that it must not read> …]
set -uo pipefail

[ "$(id -u)" = 0 ] && [ $# -ge 1 ] || { echo "usage: sudo $0 <runner> [<directory> ...]" >&2; exit 2; }
runner="$1"
shift
[[ "$runner" =~ ^[a-z0-9][a-z0-9-]*$ ]] || { echo "error: \`$runner\` is no name of a runner." >&2; exit 2; }
user="_fartlek-linux-$runner"
id "$user" > /dev/null 2>&1 || { echo "error: There is no user \`$user\`. Is \`$runner\` a Linux runner?" >&2; exit 2; }
broken=0
told() { if [ "$1" = 0 ]; then echo "held    LNX-27  $2"; else echo "BROKEN  LNX-27  $2"; broken=1; fi; }

processes="$(ps -axo user=,pid=,comm= | grep -F Virtualization.VirtualMachine)"
echo "$processes"
machines="$(awk '{ print $1 }' <<< "$processes")"
# ps may cut a long name.
grep -q "^${user:0:16}" <<< "$machines"
told $? "a machine runs as $user"
! grep -qx root <<< "$machines"
told $? "no machine runs as root"

# Without this, that the user cannot do something would mean nothing.
sudo -u "$user" /bin/ls / > /dev/null 2>&1
told $? "$user can run a program at all, so that the rest means something"

for directory in /var/db/fartlek/linux/runners /var/root "${SUDO_USER:+/Users/$SUDO_USER}" "$@"; do
  [ -d "$directory" ] || continue
  ! sudo -u "$user" /bin/ls "$directory" > /dev/null 2>&1
  told $? "$user cannot list $directory"
done
# Each owner's GitHub App has its key in a file of its own.
for file in /var/db/fartlek/linux/*.pem /var/db/fartlek/store.db; do
  [ -e "$file" ] || { echo "not checked: there is no $file"; continue; }
  ! sudo -u "$user" /bin/cat "$file" > /dev/null 2>&1
  told $? "$user cannot read $file"
done
! sudo -u "$user" /usr/bin/sudo -n true > /dev/null 2>&1
told $? "$user cannot become root"
exit "$broken"
