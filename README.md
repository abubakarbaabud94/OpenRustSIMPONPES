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

## Pustaka yang disertakan

- [htmx](https://htmx.org) 2.0.11 (`static/htmx.min.js`)
