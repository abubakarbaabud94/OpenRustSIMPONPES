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
stub_pid=""
cleanup() {
  for pid in "$server_pid" "$stub_pid"; do
    if [ -n "$pid" ]; then
      kill "$pid" 2>/dev/null || true
      wait "$pid" 2>/dev/null || true
    fi
  done
  rm -rf "$data_dir"
}
trap cleanup EXIT
trap 'exit 130' INT TERM

port="$(node -e 'const s = require("net").createServer(); s.listen(0, () => { console.log(s.address().port); s.close(); });')"
url="http://127.0.0.1:$port"

# A stand-in for Meta: the server must never reach the real one from a test.
node tests/e2e/stub.mjs > "$data_dir/stub.port" &
stub_pid=$!
for _ in $(seq 100); do
  [ -s "$data_dir/stub.port" ] && break
  sleep 0.1
done
stub_url="http://127.0.0.1:$(cat "$data_dir/stub.port")"

# The stub is also the proxy, so that it sees any request meant for elsewhere.
OPENRUSTSIMPONPES_GRAPH_URL="$stub_url" \
  HTTP_PROXY="$stub_url" HTTPS_PROXY="$stub_url" ALL_PROXY="$stub_url" \
  http_proxy="$stub_url" https_proxy="$stub_url" all_proxy="$stub_url" \
  NO_PROXY=127.0.0.1,localhost no_proxy=127.0.0.1,localhost \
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

if ! BASE_URL="$url" STUB_URL="$stub_url" node tests/e2e/smoke.mjs; then
  echo "--- Log server ---" >&2
  cat "$data_dir/server.log" >&2
  exit 1
fi
