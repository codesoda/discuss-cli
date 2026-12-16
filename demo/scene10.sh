#!/bin/bash
# Scene 10: show the transcript from the completed PR discussion. Run from repo root.
set -e
CAP=demo/captures/scene6.ndjsonl
clear

printf '\033[1;36m⏺ demo\033[0m  Done returns the PR discussion in the session transcript.\n\n'
sleep 0.7
printf '\033[2m'
grep '"session.done"' "$CAP" | head -c 760
printf '\033[0m…\n\n'
sleep 1.0
printf '\033[1;32m✓ Read-only PR review complete\033[0m\n'
printf '  No gh command ran. Nothing was sent to GitHub. No history was saved.\n'
sleep 3
