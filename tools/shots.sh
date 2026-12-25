#!/bin/sh
# Development helper: photographs the given demo scenes into shots/, three at a time.
# Usage: tools/shots.sh home four multi ...   (after: cargo build --features devtools)
APP=target/debug/mao-sshclient.exe
[ -f "$APP" ] || APP=target/debug/mao-sshclient
mkdir -p shots
while [ $# -gt 0 ]; do
  for scene in "$1" "$2" "$3"; do
    [ -n "$scene" ] && "$APP" --demo "$scene" --vault target/none.json --screenshot "shots/$scene.png" &
  done
  wait
  shift; [ $# -gt 0 ] && shift; [ $# -gt 0 ] && shift
done
