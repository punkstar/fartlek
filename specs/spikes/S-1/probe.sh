#!/bin/bash
# Spike S-1. Writes down what a process gets when launchd runs it (questions 4 to 7).
# Usage: probe.sh <directory to write to> <name of the arrangement>
set -u
out="$1/$2-$(date +%Y%m%dT%H%M%S)-$$.txt"
{
  echo "arrangement: $2"
  echo "now: $(date)"
  echo "booted: $(sysctl -n kern.boottime)"
  echo "at the console: $(stat -f %Su /dev/console)"
  echo "id: $(id)"
  echo "session: $(launchctl managername 2>&1)"
  echo "session's user: $(launchctl manageruid 2>&1)"
  echo "directory: $PWD"
  echo "umask: $(umask)"
  echo "open files: $(ulimit -n)"
  echo "--- environment"
  env | sort
  echo "--- can it write to its home?"
  if touch "$HOME/.fartlek-spike" 2>&1; then echo yes; rm -f "$HOME/.fartlek-spike"; fi
  echo "--- per-user services"
  launchctl print "user/$(id -u)" 2>&1 | head -5
  echo "--- keychains"
  security list-keychains 2>&1
  security default-keychain 2>&1
} >"$out" 2>&1
# Stays, so that what launchd says about a running service can be read.
exec sleep 86400
