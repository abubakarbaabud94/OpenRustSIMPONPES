#!/usr/bin/env bash
# Prints the size of a program and fails above 25 MB, the limit of the project.
# Usage: .github/check-size.sh PROGRAM
set -euo pipefail

readonly LIMIT=25000000
size="$(wc -c < "$1" | tr -d ' ')"
echo "Ukuran $1: $size byte (batas $LIMIT)"
if [ "$size" -gt "$LIMIT" ]; then
  echo "Program lebih besar dari 25 MB." >&2
  exit 1
fi
