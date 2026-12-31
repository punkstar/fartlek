#!/bin/bash
# Spike S-1, question 8. Notes which signal it and its child get when the service is stopped.
note() { echo "$(date +%s) $1" >>"$out/stops.txt"; }
out="$1"
(
  trap 'note "child got TERM"' TERM
  trap 'note "child got INT"' INT
  for _ in $(seq 1 86400); do sleep 1; done
) &
trap 'note "parent got TERM"' TERM
trap 'note "parent got INT"' INT
note "started, parent $$, child $!"
# Goes on after a signal, to show how long launchd waits before it kills.
for _ in $(seq 1 86400); do sleep 1; note "parent alive"; done
