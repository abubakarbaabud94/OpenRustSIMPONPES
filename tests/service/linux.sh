#!/usr/bin/env bash
# Installs the program as a real systemd service, uses it as a pondok would, and
# removes it again. For the machines of the CI only: it changes the system.
#
# Usage: CI=true tests/service/linux.sh target/release/openrustsimponpes
# Run it as an ordinary user who may use sudo without a password.
set -euo pipefail

if [ "${CI:-}" != true ]; then
  echo "Uji ini memasang layanan sungguhan, jadi hanya jalan di CI (CI=true)." >&2
  exit 2
fi

readonly NAME=openrustsimponpes
readonly UNIT="/etc/systemd/system/$NAME.service"
readonly PORT=18080
readonly HELD="Folder data sedang dipakai program lain."
built="$(realpath "${1:?Tulis lokasi program yang diuji.}")"

if [ "$(id -u)" = 0 ]; then
  echo "Jalankan sebagai pengguna biasa: layanan memakai akun itu." >&2
  exit 2
fi
if [ -e "$UNIT" ]; then
  echo "Layanan $NAME sudah ada di PC ini." >&2
  exit 2
fi

# Not in a temporary folder, which the program refuses. Spaces on purpose.
base="$(mktemp -d "$HOME/uji layanan XXXXXX")"
program="$base/Program Pondok/$NAME"
data="$base/Data Pondok"
manual_log="$base/manual.log"
manual_pid=""

step() { printf '\n== %s\n' "$*"; }
ok() { echo "   ok: $*"; }
fail() {
  echo "   GAGAL: $*" >&2
  exit 1
}

# shellcheck disable=SC2329 # used by the trap
finish() {
  local status=$?
  trap - EXIT
  set +e
  if [ "$status" != 0 ]; then
    echo
    echo "--- systemctl status ---"
    sudo systemctl status "$NAME" --no-pager --full
    echo "--- unit ---"
    sudo cat "$UNIT"
    echo "--- journalctl ---"
    sudo journalctl -u "$NAME" --no-pager -n 200
    echo "--- program yang dijalankan sendiri ---"
    cat "$manual_log"
    echo "--- folder ---"
    ls -laR "$base"
  fi 2>&1
  [ -z "$manual_pid" ] || kill -KILL "$manual_pid" 2> /dev/null
  if [ -e "$UNIT" ]; then
    sudo "$program" uninstall-service > /dev/null 2>&1
  fi
  rm -rf "$base"
  if [ "$status" = 0 ]; then
    printf '\nUji layanan Linux lulus.\n'
  else
    printf '\nUji layanan Linux GAGAL.\n' >&2
  fi
  exit "$status"
}
trap finish EXIT

url="http://127.0.0.1:$PORT"
healthy() {
  [ "$(curl --silent --noproxy '*' --max-time 2 "$url/health" || true)" = ok ]
}
# until_true SECONDS WHAT COMMAND...
until_true() {
  local limit=$1 what=$2 end
  shift 2
  end=$((SECONDS + limit))
  until "$@"; do
    [ "$SECONDS" -lt "$end" ] || fail "$what (ditunggu $limit detik)"
    sleep 0.5
  done
  ok "$what"
}
property() { systemctl show "$NAME" --property="$1" --value; }
expect_property() {
  local found
  found="$(property "$1")"
  [ "$found" = "$2" ] || fail "$1 adalah '$found', seharusnya '$2'"
  ok "$1=$found"
}
is_active() { [ "$(property ActiveState)" = active ]; }
# The service itself answers: it runs, with a process other than $1.
serves_as_other_than() {
  local pid
  pid="$(property MainPID)"
  is_active && [ "$pid" != 0 ] && [ "$pid" != "$1" ] && healthy
}
failed_starts() {
  sudo journalctl -u "$NAME" --no-pager --output=cat | grep --count --fixed-strings "$HELD" || true
}
has_failed_starts() { [ "$(failed_starts)" -ge "$1" ]; }
# Where the first page leads: /setup for an empty database, /login otherwise.
first_page() {
  curl --silent --noproxy '*' --max-time 5 --output /dev/null --write-out '%{redirect_url}' "$url/"
}
start_manually() {
  "$program" --data-dir "$data" --no-browser > "$manual_log" 2>&1 &
  manual_pid=$!
  until_true 30 "program yang dijalankan sendiri menjawab" healthy
  kill -0 "$manual_pid" || fail "yang menjawab bukan program yang dijalankan sendiri"
}
stop_manually() {
  kill -TERM "$manual_pid"
  wait "$manual_pid" || fail "program yang dijalankan sendiri berakhir dengan galat"
  manual_pid=""
}

step "Menyiapkan folder program dan folder data dengan spasi"
mkdir -p "$(dirname "$program")" "$data"
cp "$built" "$program"
chmod 755 "$program"
echo "port = $PORT" > "$data/config.toml"
healthy && fail "sudah ada program di port $PORT"
ok "$program"

step "Memasang layanan"
sudo "$program" --data-dir "$data" install-service
healthy || fail "/health tidak menjawab setelah pemasangan"
ok "/health menjawab ok"
is_active || fail "layanan tidak aktif"

step "Pengaturan layanan di systemd"
sudo cat "$UNIT"
expect_property LoadState loaded
expect_property UnitFileState enabled
expect_property Type exec
expect_property User "$(id -un)"
expect_property Restart on-failure
expect_property RestartUSec 5s
expect_property TimeoutStopUSec "1min 15s"
expect_property StartLimitIntervalUSec 0
expect_property NoNewPrivileges yes
owner="$(ps -o user= -p "$(property MainPID)" | tr -d ' ')"
[ "$owner" = "$(ps -o user= -p $$ | tr -d ' ')" ] || fail "layanan berjalan sebagai $owner"
ok "layanan berjalan sebagai $owner"

step "Pemasangan kedua ditolak"
if told="$(sudo "$program" --data-dir "$data" install-service 2>&1)"; then
  fail "diterima: $told"
fi
[[ "$told" == *"Layanan sudah terpasang."* ]] || fail "pesannya: $told"
serves_as_other_than 0 || fail "layanan yang sudah ada terganggu"
ok "ditolak, dan layanan tetap berjalan"

step "Mengisi pengaturan awal, sebagai tanda di database"
[ "$(first_page)" = "$url/setup" ] || fail "halaman pertama: $(first_page)"
answer="$(curl --silent --noproxy '*' --output /dev/null --write-out '%{http_code}' \
  --form-string "pondok_name=Pondok Uji" --form-string "address=" \
  --form-string "full_name=Admin Uji" --form-string "username=admin" \
  --form-string "password=rahasia-uji-1" --form-string "password_confirm=rahasia-uji-1" \
  --form-string "bank_name=" --form-string "account_number=" --form-string "account_holder=" \
  "$url/setup")"
[ "$answer" = 303 ] || fail "pengaturan awal dijawab $answer"
[ "$(first_page)" = "$url/login" ] || fail "halaman pertama: $(first_page)"
ok "pengaturan awal tersimpan"

step "Menghentikan layanan"
sudo systemctl stop "$NAME"
expect_property ActiveState inactive
expect_property Result success
sleep 7
expect_property ActiveState inactive
healthy && fail "/health masih menjawab"
ok "layanan tetap berhenti, juga setelah jeda mulai ulang"

step "Memulai layanan lagi"
sudo systemctl start "$NAME"
until_true 30 "layanan menjawab" serves_as_other_than 0

step "Mematikan prosesnya dengan paksa"
before="$(property MainPID)"
sudo kill -KILL "$before"
until_true 60 "layanan hidup lagi dengan proses lain" serves_as_other_than "$before"
[ "$(property NRestarts)" -ge 1 ] || fail "NRestarts adalah $(property NRestarts)"
ok "NRestarts=$(property NRestarts)"

step "Layanan dimulai saat program yang dijalankan sendiri memakai folder data"
sudo systemctl stop "$NAME"
start_manually
sudo systemctl start "$NAME" || true
until_true 60 "layanan mencoba lagi sedikitnya 3 kali" has_failed_starts 3
kill -0 "$manual_pid" || fail "program yang dijalankan sendiri ikut berhenti"
healthy || fail "program yang dijalankan sendiri tidak menjawab lagi"
ok "program yang dijalankan sendiri tidak terganggu"
stop_manually
until_true 60 "layanan mengambil alih setelah program itu ditutup" serves_as_other_than 0

step "Mencopot layanan yang sedang berjalan"
echo "jangan dihapus" > "$data/uploads/penanda.txt"
sudo "$program" uninstall-service
[ ! -e "$UNIT" ] || fail "$UNIT masih ada"
expect_property LoadState not-found
healthy && fail "/health masih menjawab"
ok "unit hilang dan program berhenti"
if told="$(sudo "$program" uninstall-service 2>&1)"; then
  fail "pencopotan kedua diterima: $told"
fi
[[ "$told" == *"Layanan belum terpasang."* ]] || fail "pesannya: $told"
ok "pencopotan kedua ditolak"

step "Data masih utuh"
[ "$(cat "$data/uploads/penanda.txt")" = "jangan dihapus" ] || fail "isi uploads berubah"
[ -s "$data/data.db" ] || fail "data.db tidak ada"
other="$(find "$data" ! -user "$(id -un)" -print)"
[ -z "$other" ] || fail "bukan milik pengguna: $other"
start_manually
[ "$(first_page)" = "$url/login" ] || fail "halaman pertama: $(first_page)"
ok "pengaturan awal masih tersimpan"
stop_manually
