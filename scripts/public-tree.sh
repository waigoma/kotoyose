#!/usr/bin/env bash
# Write the files Git tracks to a new directory so the leak checks see what would be published.
# Without a revision, the working-tree contents of tracked files are written (what a commit
# would take). With a revision, that commit's tree is written (what a push would send).
set -euo pipefail

out=${1:?usage: scripts/public-tree.sh <new-directory> [revision]}
if [ -e "$out" ] && [ -n "$(ls -A "$out")" ]; then
  echo "output must be an empty or missing directory" >&2
  exit 1
fi
mkdir -p "$out"
if [ $# -ge 2 ]; then
  git archive --format=tar "$2" | tar -x -C "$out"
else
  git ls-files -z --cached | while IFS= read -r -d '' path; do
    if [ -e "$path" ] || [ -L "$path" ]; then printf '%s\0' "$path"; fi
  done | tar --null --no-recursion -T - -cf - | tar -x -C "$out"
fi
