#!/bin/bash
# Spike S-3. What a job does inside a desktop session. launchd runs it as the user who is signed in.
# Usage: job.sh <directory to write to> <name of this run> <mac, simulator or both>
set -u
out="$1/$2.txt"
name="$2"
project="$(cd "$(dirname "$0")/.." && pwd)/project"
work="$HOME/fartlek-spike-work/$name"
rm -rf "$work"; mkdir -p "$work"; cd "$work" || exit 1
try() {
  local what="$1" longest="$2" from; shift 2
  from=$(date +%s)
  echo "=== $what: $*"
  # macOS has no timeout(1). One that waits for an answer on the screen must not hold up the rest.
  /usr/bin/perl -e 'alarm shift; exec @ARGV or die "cannot run it: $!\n"' "$longest" "$@" 2>&1 | tail -40
  echo "--- exit ${PIPESTATUS[0]}, $(($(date +%s) - from)) seconds"
}
state() {
  echo "=== the desktop, $1: at the console: $(stat -f %Su /dev/console), session: $(launchctl managername 2>&1)," \
    "locked: $(ioreg -n Root -d1 -a | grep -A1 CGSSessionScreenIsLocked | grep -c '<true/>')"
}
{
  echo "run: $name, $(id -un), $(date), macOS $(sw_vers -productVersion)"
  cp -R "$project" project && cd project || exit 1
  state before

  # Which desktops this job can see windows of. Only how many, and whose, without names or titles.
  cat >"$work/windows.swift" <<'SWIFT'
import CoreGraphics
import Foundation
let all = CGWindowListCopyWindowInfo([.optionAll], kCGNullWindowID) as? [[String: Any]]
guard let all else { print("no window server"); exit(1) }
for window in all { print(window[kCGWindowOwnerPID as String] ?? 0) }
SWIFT
  echo "=== whose windows it can see (how many, user)"
  /usr/bin/perl -e 'alarm 120; exec @ARGV' xcrun swift "$work/windows.swift" >"$work/owners" 2>&1
  echo "--- exit $?"
  sort -u "$work/owners" | while read -r process; do ps -o user= -p "$process" 2>/dev/null; done | sort | uniq -c

  if [ "$3" != simulator ]; then
    try "build for the Mac" 600 xcodebuild -project Spike.xcodeproj -scheme Spike -destination platform=macOS \
      -derivedDataPath "$work/derived" -quiet build-for-testing
    state "just before the Mac test"
    try "Mac UI test" 180 xcodebuild -project Spike.xcodeproj -scheme Spike -destination platform=macOS \
      -derivedDataPath "$work/derived" test-without-building
  fi

  if [ "$3" != mac ]; then
    device=''
    # The newest first. Not every kind can be made with the iOS that is installed.
    for kind in $(xcrun simctl list devicetypes | sed -n 's/.*(\(com.apple.CoreSimulator.SimDeviceType.iPhone[^)]*\)).*/\1/p' | tail -r); do
      device=$(xcrun simctl create fartlek-spike "$kind" 2>/dev/null) && break
      device=''
    done
    if [ -n "$device" ]; then
      echo "=== simulator: $kind"
      try "boot it" 300 xcrun simctl bootstatus "$device" -b
      try "simulator UI test" 900 xcodebuild -project Spike.xcodeproj -scheme Spike -destination "id=$device" \
        -derivedDataPath "$work/derived-ios" test
      try "delete it" 120 sh -c "xcrun simctl shutdown '$device'; xcrun simctl delete '$device'"
    else
      echo "=== no iOS simulator could be made"
    fi
  fi
  state after
  echo "=== finished"
} >"$out" 2>&1
rm -rf "$work"
