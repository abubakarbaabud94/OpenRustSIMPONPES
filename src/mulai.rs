//! The page "Mulai", which leads a new pondok through the first steps. Whether
//! a step is done always follows from the data, so that one can be open again.

use askama::Template;
use axum::Router;
use axum::extract::State;
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use serde_json::json;
use sqlx::SqlitePool;

use crate::app::AppState;
use crate::auth::{self, CurrentUser, Role};
use crate::error::AppError;
use crate::finance::settings;
use crate::hafalan::settings as hafalan_settings;
use crate::wa::settings::{self as wa_settings, Mode};
use crate::{audit, backup, users};

/// `1` once the admin does not want the progress on the home page any more.
const HIDDEN_KEY: &str = "mulai_selesai";

pub struct Step {
    pub title: &'static str,
    /// What it is for and what to do there.
    pub help: &'static str,
    pub done: bool,
    /// The state it is in.
    pub detail: String,
    pub href: &'static str,
    pub optional: bool,
}

#[derive(sqlx::FromRow)]
struct Counts {
    santri: i64,
    active_santri: i64,
    classes: i64,
    rooms: i64,
    treasurers: i64,
    halaqahs: i64,
    /// Those whose ustadz may still log in; nobody else can record for them.
    taught: i64,
    fees: i64,
    guardians: i64,
}

/// `3 kelas`, or `belum ada kelas`.
fn some(count: i64, noun: &str) -> String {
    match count {
        0 => format!("belum ada {noun}"),
        _ => format!("{count} {noun}"),
    }
}

/// The parts as one line that begins with a capital.
fn line(parts: &[String]) -> String {
    let line = parts.join(", ");
    let mut letters = line.chars();
    let first = letters.next().map(|first| first.to_ascii_uppercase());
    first.into_iter().chain(letters).collect()
}

/// The steps in their order. WhatsApp is optional but comes before the fees: only
/// guardians registered by then get a message about the first bills.
pub async fn steps(pool: &SqlitePool) -> anyhow::Result<Vec<Step>> {
    let counts: Counts = sqlx::query_as(
        "SELECT (SELECT COUNT(*) FROM santri) AS santri, \
         (SELECT COUNT(*) FROM santri WHERE status = 'aktif') AS active_santri, \
         (SELECT COUNT(*) FROM classes) AS classes, \
         (SELECT COUNT(*) FROM rooms) AS rooms, \
         (SELECT COUNT(*) FROM users u JOIN user_roles r ON r.user_id = u.id \
          WHERE u.active = 1 AND r.role = ?) AS treasurers, \
         (SELECT COUNT(*) FROM halaqahs) AS halaqahs, \
         (SELECT COUNT(*) FROM halaqahs WHERE ustadz_user_id IN \
          (SELECT u.id FROM users u JOIN user_roles r ON r.user_id = u.id \
           WHERE u.active = 1 AND r.role = ?)) AS taught, \
         (SELECT COUNT(*) FROM fee_types WHERE active = 1) AS fees, \
         (SELECT COUNT(*) FROM guardians WHERE wa_status = 'terdaftar') AS guardians",
    )
    .bind(Role::Bendahara.as_str())
    .bind(Role::Ustadz.as_str())
    .fetch_one(pool)
    .await?;
    let teachers = users::list_ustadz(pool).await?.len() as i64;
    let accounts = settings::list_accounts(pool, true).await?.len() as i64;
    let types = hafalan_settings::types(pool, true).await?;
    let mode = wa_settings::mode(pool).await?;
    let second_folder = backup::second_folder(pool).await?;

    let type_names: Vec<_> = types
        .iter()
        .filter(|kind| kind.active)
        .map(|kind| kind.name.as_str())
        .collect();
    Ok(vec![
        Step {
            title: "Impor santri dan wali",
            help: "Masukkan data semua santri dan walinya sekaligus dari file Excel atau CSV. \
                   Templatnya bisa diunduh di sana.",
            done: counts.active_santri > 0,
            detail: match (counts.santri, counts.active_santri) {
                (1.., 0) => "Tidak ada santri aktif".to_owned(),
                (_, 0) => "Belum ada santri".to_owned(),
                (_, active) => format!("{active} santri aktif"),
            },
            href: "/impor",
            optional: false,
        },
        Step {
            title: "Periksa kelas dan kamar",
            help: "Santri dikelompokkan menurut kelas dan kamar. Yang tertulis di file impor sudah \
                   dibuat otomatis; tambahkan yang belum ada. Kamar ada di Pengaturan, bagian Kamar.",
            done: counts.classes > 0 && counts.rooms > 0,
            detail: line(&[some(counts.classes, "kelas"), some(counts.rooms, "kamar")]),
            href: "/kelas",
            optional: false,
        },
        Step {
            title: "Tambah bendahara dan ustadz",
            help: "Buat akun untuk yang mencatat pembayaran dan yang mencatat hafalan, supaya \
                   masing-masing masuk dengan akunnya sendiri.",
            done: counts.treasurers > 0 && teachers > 0,
            detail: line(&[
                some(counts.treasurers, "bendahara"),
                some(teachers, "ustadz"),
            ]),
            href: "/pengguna/baru",
            optional: false,
        },
        Step {
            title: "Buat halaqah dan pilih ustadznya",
            help: "Halaqah adalah kelompok hafalan. Tekan Tambah halaqah, atau buka halaqah yang \
                   sudah ada, lalu pilih ustadznya. Santri masuk ke halaqah lewat kolom Halaqah \
                   di file impor, atau lewat Ubah data santri di halaman santrinya. Ustadz hanya \
                   bisa mencatat setoran santri di halaqahnya sendiri.",
            done: counts.taught > 0,
            detail: match counts.halaqahs {
                0 => "Belum ada halaqah".to_owned(),
                all => format!("{} dari {all} halaqah punya ustadz", counts.taught),
            },
            href: "/halaqah",
            optional: false,
        },
        Step {
            title: "Isi rekening tujuan",
            help: "Tambahkan rekening pondok, supaya wali tahu ke mana harus transfer.",
            done: accounts > 0,
            detail: line(&[some(accounts, "rekening aktif")]),
            href: "/keuangan/pengaturan",
            optional: false,
        },
        Step {
            title: "Pilih cara kirim WhatsApp",
            help: "Mode awalnya Manual: pesan ke wali Anda kirim satu per satu, dan tidak ada yang \
                   perlu diubah di halaman Pengaturan WhatsApp. Untuk setiap wali yang setuju, \
                   buka santrinya di Santri, tekan Ubah wali, centang \"Wali sudah setuju \
                   menerima pesan WhatsApp\", isi Cara persetujuan, lalu tekan Simpan. Mode API \
                   resmi mengirim otomatis, tetapi perlu akun Meta.",
            done: mode == Mode::Api || counts.guardians > 0,
            detail: format!(
                "Mode {}, {}",
                match mode {
                    Mode::Manual => "Manual",
                    Mode::Api => "API resmi",
                },
                some(counts.guardians, "wali terdaftar")
            ),
            href: "/wa/pengaturan",
            optional: true,
        },
        Step {
            title: "Buat jenis tagihan",
            help: "Tentukan apa saja yang ditagih dan berapa nominalnya, misalnya SPP setiap bulan.",
            done: counts.fees > 0,
            detail: line(&[some(counts.fees, "jenis tagihan aktif")]),
            href: "/keuangan/jenis",
            optional: false,
        },
        Step {
            title: "Pilih jenis setoran hafalan",
            help: "Pilih nama jenis setoran yang dipakai di pondok, misalnya Ziyadah dan Murajaah. \
                   Ustadz baru bisa mencatat setoran sesudah ini dipilih.",
            // The page offers the ready-made sets only while there is no type.
            done: !types.is_empty(),
            detail: match type_names.is_empty() {
                true => "Belum dipilih".to_owned(),
                false => type_names.join(", "),
            },
            href: "/hafalan/pengaturan",
            optional: true,
        },
        Step {
            title: "Atur folder backup kedua",
            help: "Backup setiap hari disalin juga ke flashdisk atau disk lain, supaya data tetap \
                   ada kalau PC ini rusak.",
            done: second_folder.is_some(),
            detail: match second_folder {
                Some(folder) => format!("Folder: {}", folder.path().display()),
                None => "Belum diisi".to_owned(),
            },
            href: "/backup",
            optional: true,
        },
    ])
}

/// How many of the required steps are done.
pub struct Progress {
    pub done: usize,
    pub total: usize,
}

impl Progress {
    fn of(steps: &[Step]) -> Progress {
        let required = || steps.iter().filter(|step| !step.optional);
        Progress {
            done: required().filter(|step| step.done).count(),
            total: required().count(),
        }
    }

    pub fn is_complete(&self) -> bool {
        self.done == self.total
    }

    /// For the home page: `None` if there is nothing to show. Never fails, as
    /// that page must still open.
    pub async fn read(pool: &SqlitePool) -> Option<Progress> {
        let read = async {
            if settings::get(pool, HIDDEN_KEY).await?.as_deref() == Some("1") {
                return Ok(None);
            }
            let progress = Progress::of(&steps(pool).await?);
            anyhow::Ok((!progress.is_complete()).then_some(progress))
        };
        read.await.unwrap_or_else(|error| {
            say_error!("failed to read the progress of the first steps: {error:?}");
            None
        })
    }
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/mulai", get(page))
        .route("/mulai/selesai", post(hide))
}

#[derive(Template)]
#[template(path = "mulai.html")]
struct Page<'a> {
    user: Option<&'a CurrentUser>,
    steps: &'a [Step],
    progress: Progress,
}

async fn page(State(state): State<AppState>, user: CurrentUser) -> Result<Response, AppError> {
    auth::require(&user, &[Role::Admin])?;
    let steps = steps(&state.pool).await?;
    let page = Page {
        user: Some(&user),
        progress: Progress::of(&steps),
        steps: &steps,
    };
    let html = page.render().map_err(anyhow::Error::from)?;
    Ok(Html(html).into_response())
}

/// Takes the progress off the home page.
async fn hide(State(state): State<AppState>, user: CurrentUser) -> Result<Redirect, AppError> {
    auth::require(&user, &[Role::Admin])?;
    let mut tx = state.pool.begin_with("BEGIN IMMEDIATE").await?;
    settings::set_in(&mut tx, HIDDEN_KEY, "1").await?;
    let detail = json!({ HIDDEN_KEY: "1" });
    audit::log(&mut *tx, Some(user.id), "update", "setting", None, detail).await?;
    tx.commit().await?;
    Ok(Redirect::to("/"))
}
