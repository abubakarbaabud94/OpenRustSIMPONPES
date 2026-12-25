#!/usr/bin/env bash
# Builds the release program and runs the browser tests against it: smoke.mjs with
# an empty data folder, then demo.mjs with the demo. Each has a server, a folder, a
# free port and a stand-in for Meta of its own. Needs Node with the `playwright`
# package and its Chromium, installed outside this repository.
set -euo pipefail
cd "$(dirname "$0")/../.."

# Lets Node find a globally installed Playwright.
export NODE_PATH="${NODE_PATH:-$(npm root -g 2>/dev/null || true)}"

cargo build --release
binary="${CARGO_TARGET_DIR:-target}/release/openrustsimponpes"

work_dir="$(mktemp -d)"
pids=()
stop() {
  for pid in "${pids[@]}"; do
    kill "$pid" 2>/dev/null || true
    wait "$pid" 2>/dev/null || true
  done
  pids=()
}
cleanup() {
  stop
  rm -rf "$work_dir"
}
trap cleanup EXIT
trap 'exit 130' INT TERM

# Usage: run_test NAME [OPTION OF THE PROGRAM]...
# Runs tests/e2e/NAME.mjs against a server started with these options.
run_test() {
  local name="$1"
  shift
  local port url stub_url ready server_pid log="$work_dir/$name.log"
  port="$(node -e 'const s = require("net").createServer(); s.listen(0, () => { console.log(s.address().port); s.close(); });')"
  url="http://127.0.0.1:$port"

  # A stand-in for Meta: the server must never reach the real one from a test.
  node tests/e2e/stub.mjs > "$work_dir/$name.stub" &
  pids+=("$!")
  for _ in $(seq 100); do
    [ -s "$work_dir/$name.stub" ] && break
    sleep 0.1
  done
  stub_url="http://127.0.0.1:$(cat "$work_dir/$name.stub")"

  # The stub is also the proxy, so that it sees any request meant for elsewhere.
  OPENRUSTSIMPONPES_GRAPH_URL="$stub_url" \
    HTTP_PROXY="$stub_url" HTTPS_PROXY="$stub_url" ALL_PROXY="$stub_url" \
    http_proxy="$stub_url" https_proxy="$stub_url" all_proxy="$stub_url" \
    NO_PROXY=127.0.0.1,localhost no_proxy=127.0.0.1,localhost \
    "$binary" "$@" --data-dir "$work_dir/$name" --port "$port" --no-browser > "$log" 2>&1 &
  server_pid=$!
  pids+=("$server_pid")

  # The demo first makes its example data, which a slow PC needs a while for.
  ready=""
  for _ in $(seq 1200); do
    # A server that stopped must not be mistaken for another one on the port.
    kill -0 "$server_pid" 2>/dev/null || break
    # The answer counts only if our server printed that it started (it does so
    # after taking the port) and is still running afterwards.
    if grep -q 'berjalan' "$log" &&
      curl --silent --fail --noproxy '*' --max-time 2 "$url/health" > /dev/null &&
      kill -0 "$server_pid" 2>/dev/null; then
      ready=1
      break
    fi
    sleep 0.1
  done
  if [ -z "$ready" ]; then
    echo "Server tidak menjawab di $url:" >&2
    cat "$log" >&2
    exit 1
  fi

  if ! BASE_URL="$url" STUB_URL="$stub_url" node "tests/e2e/$name.mjs"; then
    echo "--- Log server ---" >&2
    cat "$log" >&2
    exit 1
  fi
  stop
}

run_test smoke
run_test demo --demo
