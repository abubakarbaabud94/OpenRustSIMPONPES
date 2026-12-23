#!/usr/bin/env bash
# Builds the release program, starts it on a free port with an empty data folder
# and runs the browser test against it. Needs Node with the `playwright` package
# and its Chromium, installed outside this repository.
set -euo pipefail
cd "$(dirname "$0")/../.."

# Lets Node find a globally installed Playwright.
export NODE_PATH="${NODE_PATH:-$(npm root -g 2>/dev/null || true)}"

cargo build --release
binary="${CARGO_TARGET_DIR:-target}/release/openrustsimponpes"

data_dir="$(mktemp -d)"
server_pid=""
cleanup() {
  if [ -n "$server_pid" ]; then
    kill "$server_pid" 2>/dev/null || true
    wait "$server_pid" 2>/dev/null || true
  fi
  rm -rf "$data_dir"
}
trap cleanup EXIT
trap 'exit 130' INT TERM

port="$(node -e 'const s = require("net").createServer(); s.listen(0, () => { console.log(s.address().port); s.close(); });')"
url="http://127.0.0.1:$port"

"$binary" --data-dir "$data_dir" --port "$port" --no-browser > "$data_dir/server.log" 2>&1 &
server_pid=$!

ready=""
for _ in $(seq 100); do
  # A server that stopped must not be mistaken for another one on the port.
  kill -0 "$server_pid" 2>/dev/null || break
  # The answer counts only if our server printed that it started (it does so
  # after taking the port) and is still running afterwards.
  if grep -q 'berjalan' "$data_dir/server.log" &&
    curl --silent --fail --noproxy '*' --max-time 2 "$url/health" > /dev/null &&
    kill -0 "$server_pid" 2>/dev/null; then
    ready=1
    break
  fi
  sleep 0.1
done
if [ -z "$ready" ]; then
  echo "Server tidak menjawab di $url:" >&2
  cat "$data_dir/server.log" >&2
  exit 1
fi

if ! BASE_URL="$url" node tests/e2e/smoke.mjs; then
  echo "--- Log server ---" >&2
  cat "$data_dir/server.log" >&2
  exit 1
fi
