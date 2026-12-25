#!/usr/bin/env bash
# Installs mdBook, which builds the guide, from its official release for Linux
# x86_64. Later steps of a workflow find it in the PATH.
# Usage: .github/install-mdbook.sh FOLDER
set -euo pipefail

# For a new version, change both, and the version in docs/panduan/src/kontributor.md.
readonly VERSION=0.5.4
readonly SHA256=3f28de05dafca9d0f2eab99c662116b0e37b89b1d96a08f8f430b9eeae958cd7

folder="${1:?Usage: .github/install-mdbook.sh FOLDER}"
if [ "$(uname -sm)" != "Linux x86_64" ]; then
  echo "install-mdbook.sh hanya untuk Linux x86_64." >&2
  exit 1
fi

download="$(mktemp -d)"
trap 'rm -rf "$download"' EXIT
curl --fail --silent --show-error --location --proto '=https' \
  --retry 3 --connect-timeout 20 --max-time 300 --output "$download/mdbook.tar.gz" \
  "https://github.com/rust-lang/mdBook/releases/download/v$VERSION/mdbook-v$VERSION-x86_64-unknown-linux-gnu.tar.gz"
# Nothing is unpacked or run before this check.
echo "$SHA256  $download/mdbook.tar.gz" | sha256sum --check --strict -

mkdir -p "$folder"
folder="$(cd "$folder" && pwd)"
tar --extract --gzip --no-same-owner --file="$download/mdbook.tar.gz" --directory="$folder" mdbook
"$folder/mdbook" --version
if [ -n "${GITHUB_PATH:-}" ]; then
  echo "$folder" >> "$GITHUB_PATH"
fi
