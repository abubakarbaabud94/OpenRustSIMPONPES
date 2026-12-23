# OpenRustSIMPONPES

Sistem informasi pesantren open source dalam satu file program (Axum, Askama, htmx, SQLite).
Masih dalam pengembangan.

## Menjalankan dari kode sumber

```sh
cargo run -- serve
```

Server berjalan di port `8080`. Pilihan yang tersedia:

- `--data-dir <folder>`: folder data (bawaan: `data/` di samping file program)
- `--port <nomor>`: port server (bawaan: isi `config.toml`)
- `--no-browser`: tidak membuka browser otomatis

## Ukuran program

Program hasil `cargo build --release` (Linux x86_64) berukuran 12,0 MB. Target: ≤ 25 MB.

## Uji browser

Uji menyeluruh di layar selebar 360 px. Butuh Node.js serta paket `playwright` dan Chromium-nya
yang dipasang di luar repositori ini. Untuk pemasangan global, `run.sh` mengisi `NODE_PATH`
dengan `npm root -g` kalau belum diisi; kalau menjalankan `smoke.mjs` langsung, awali dengan
`NODE_PATH="$(npm root -g)"`.

```sh
tests/e2e/run.sh
```

Skrip membangun versi release, menjalankannya dengan folder data sementara, lalu menyimpan
tangkapan layar di `target/screenshots/`.

## Pustaka yang disertakan

- [htmx](https://htmx.org) 2.0.11 (`static/htmx.min.js`)
