# Absensi jamaah Implementation Plan

> **For agentic workers:** dikerjakan langsung (native) dengan superpowers:executing-plans, tanpa subagent, sesuai permintaan pemilik.

**Goal:** Petugas mencatat jamaah per salat dengan menandai yang tidak hadir, dan melihat siapa yang sering alpa.

**Architecture:** Modul baru `src/absensi/` (`mod.rs` tipe dan hak, `settings.rs`, `lembar.rs`, `rekap.rs`, `routes.rs`), migrasi `0005`, templat `templates/absensi/`, dan satu skrip kecil `static/absensi.js`. Hak petugas dibaca bersama sesi ke `CurrentUser.attendance`.

**Tech Stack:** Axum, Askama, htmx, SQLx/SQLite; tidak ada pustaka baru.

**Spec:** `docs/superpowers/specs/2026-12-26-absensi-jamaah-design.md`

## Global Constraints

- Migrasi 0001–0004 tidak diubah. Program paling besar 25.000.000 byte.
- Rekap dan CSV hanya menulis "Uzur"; log aktivitas tanpa nama dan tanpa haid.
- Halaman tetap bisa dipakai tanpa JavaScript.

## Review Focus

1. Dua petugas menyimpan lembar yang sama: yang kedua mendapat pesan, tidak menimpa.
2. Tombol Simpan tertekan dua kali: tersimpan sekali, tanpa pesan salah.
3. Santri masuk atau keluar di antara membuka dan menyimpan: lembar tetap tersimpan, yang tidak tampil di layar tidak tercatat.
4. Sambungan putus saat menyimpan: tanda tetap di layar.
5. Petugas putra membuka alamat putri, atau petugas yang perannya dicabut: ditolak.

## Tasks

- [x] **1. Data dan aturan** — `migrations/0005_absensi.sql`, `src/absensi/{mod,settings,lembar,rekap}.rs`, `src/auth/{mod,session}.rs`. Uji `tests/t44_absensi.rs`: aturan di bagian 4 dan 6 rancangan, dan kelima baris di atas.
- [x] **2. Halaman** — `src/absensi/routes.rs`, `templates/absensi/*.html`, `static/{absensi.js,app.css}`, menu. Uji lewat HTTP di file yang sama.
- [x] **3. Demo, panduan, README, uji browser** — `src/demo/seed.rs`, `docs/panduan/src/absensi.md`, `tests/e2e/{demo,panduan}.mjs`; uji `t38`.
- [x] **4. Ukur** tiga tahun data (200 santri, lima waktu): ukuran database dan lama rekap 30 hari serta setahun.
- [ ] **5. Semua gerbang**, cabang `plan-10-absensi`, CI tiga sistem, lalu `main`.
