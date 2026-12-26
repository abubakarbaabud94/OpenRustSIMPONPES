//! The example data: an invented pondok that has used the program for three
//! months. Nothing in it is random, and it goes through the functions that the
//! pages use, so that it is what the program itself would have stored. Only the
//! times are put right afterwards, as those functions write down the real one.

use std::collections::HashMap;
use std::fmt::Debug;
use std::fs;
use std::pin::Pin;
use std::sync::Arc;

use anyhow::{Context, anyhow};
use serde_json::{Value, json};
use sqlx::{AssertSqlSafe, SqlitePool};
use time::{Date, Duration, Month, OffsetDateTime, Weekday};

use super::photo;
use super::{ACCOUNTS, Demo, KEY, PASSWORD};
use crate::absensi::lembar::{self, Key};
use crate::absensi::settings as attendance_settings;
use crate::absensi::{Part, Prayer, Status};
use crate::app::AppState;
use crate::auth::{CurrentUser, Role, password};
use crate::config::{self, DataDir};
use crate::finance::billing::{self, GroupSpec, Target};
use crate::finance::clock::{self, Zone};
use crate::finance::date_label;
use crate::finance::fees::{self, DiscountInput, FeeInput};
use crate::finance::payments::{self, Method, NewPayment};
use crate::finance::settings::{self, AccountInput};
use crate::finance::transfers::{self, Acceptance, Leftover};
use crate::hafalan::setoran::{self, NewSetoran};
use crate::hafalan::settings::{self as hafalan_settings, Preset};
use crate::master::{self, Kind, MasterKind};
use crate::quran::{self, Ayah, Order, Range};
use crate::server::Lifecycle;
use crate::setup::code::SetupCode;
use crate::wa::{notify, settings as wa_settings, webhook};
use crate::wali::{self, Choice, Consent};
use crate::{db, santri, users};

/// A guardian to try the simulator with.
pub struct Guardian {
    pub wa_number: &'static str,
    /// Of a child whose primary contact this is.
    pub nis: &'static str,
    /// For the user.
    pub about: &'static str,
}

pub const GUARDIANS: [Guardian; 6] = [
    Guardian {
        wa_number: "6280039506172",
        nis: "12015",
        about: "Terdaftar, satu anak",
    },
    Guardian {
        wa_number: "6280060617283",
        nis: "12006",
        about: "Terdaftar, dua anak",
    },
    Guardian {
        wa_number: "6280010740740",
        nis: "12023",
        about: "Terdaftar, masih menunggak",
    },
    Guardian {
        wa_number: "6280045308641",
        nis: "12004",
        about: "Belum terdaftar",
    },
    Guardian {
        wa_number: "6280058518518",
        nis: "12041",
        about: "Sudah berhenti menerima pesan",
    },
    Guardian {
        wa_number: "6280031358025",
        nis: "12345",
        about: "Belum terdaftar, wali santri NIS 12345",
    },
];

pub(super) const PONDOK: &str = "Pondok Contoh Al-Hidayah";
pub(super) const ACCOUNT_NUMBER: &str = "7001234567";
const SPP: &str = "SPP";
const MAKAN: &str = "Uang makan";
const DAFTAR_ULANG: &str = "Daftar ulang";

const BOYS: &str = "Ahmad Muhammad Abdullah Fajar Rizki Hafizh Ilham Yusuf Ibrahim Zaki Farhan Umar \
    Hasan Naufal Bilal Rafi Salman Dzaki Arif Luthfi";
const BOYS_SECOND: &str = "Ramadhan Hidayat Maulana Firdaus Nugroho Saputra Al-Farisi Pratama \
    Kurniawan Syahputra Hakim Fauzan Setiawan Mubarak Wijaya Santoso Ar-Rasyid Habibi Abdillah \
    Prasetyo";
const GIRLS: &str = "Aisyah Fatimah Khadijah Zahra Nabila Salsabila Hafshah Maryam Naila Safira \
    Annisa Shofia Khoirunnisa Nadia Alya Rahma Syifa Hanifah Laila Putri";
const GIRLS_SECOND: &str = "Azzahra Rahmawati Ramadhani Lestari Nurjannah Maulida Fitriani \
    Puspitasari Kamila Mahmudah Aulia Humaira Amalia Zakiyah Safitri Husna Anggraini Wulandari \
    Mufidah Hasanah";
const FATHERS: &str = "Slamet Bambang Suparman Agus Hendra Mulyono Sutrisno Joko Asep Dedi Wahyu \
    Budi Eko Supriyadi Imam Mukhlis Nur Sholeh Taufik Yanto";
const FATHERS_SECOND: &str = "Raharjo Santoso Susanto Hidayat Gunawan Wibowo Hartono Rohman Suryadi \
    Purnomo Kusuma Maulana Hakim Firmansyah Waluyo Syarifudin Sanusi Basuki Nurdin Hamid";
const MOTHERS: &str = "Siti Sri Dewi Yuni Ratna Nur Endang Lilis";
const MOTHERS_SECOND: &str = "Aminah Lestari Rahayu Hasanah Handayani Maryati Kurniasih Suryani";
const STREETS: &str = "Melati Mawar Kenanga Cempaka Anggrek Merdeka Pahlawan Masjid Pasar Sawah";
const VILLAGES: &str = "Sukamaju Mekarsari Karanganyar Sumberejo Tanjungsari Wonosari Cibeureum";

const CLASSES: [&str; 6] = ["VII A", "VII B", "VIII A", "VIII B", "IX A", "IX B"];
/// The first four are for boys, as are those of the halaqah.
const ROOMS: [&str; 8] = [
    "Abu Bakar",
    "Umar bin Khattab",
    "Utsman bin Affan",
    "Ali bin Abi Thalib",
    "Khadijah",
    "Aisyah",
    "Fatimah",
    "Hafshah",
];
const HALAQAHS: [&str; 8] = [
    "Al-Fatih",
    "Al-Furqan",
    "An-Nur",
    "Ar-Rahman",
    "Al-Kautsar",
    "As-Sakinah",
    "Al-Ikhlas",
    "Ar-Rayyan",
];
/// The halaqah are shared out two by two, first to the account `ustadz`.
const TEACHERS: [(&str, &str); 3] = [
    ("salman", "Ust. Salman Hakim"),
    ("halimah", "Ustadzah Halimah"),
    ("maryam", "Ustadzah Maryam Husna"),
];

// Santri and guardians are counted from 0 in the order they are made. Santri n
// has guardian n, up to `FAMILIES`; those after it are the brothers and sisters,
// and the last one is NIS 12345.
const SANTRI: usize = 125;
const FAMILIES: usize = 107;
const LAST: usize = SANTRI - 1;
const GRADUATED: [usize; 3] = [0, 1, 2];
const LEFT: [usize; 2] = [30, 77];
/// The days before today with attendance.
const ATTENDANCE_DAYS: i64 = 14;
/// Two mothers, as the second contact of these santri.
const SECOND_CONTACTS: [usize; 2] = [7, 50];
const WITHOUT_NUMBER: [usize; 3] = [10, 52, 94];
const STOPPED: [usize; 2] = [40, 75];
/// (santri, kind, value, reason, fee).
const DISCOUNTS: [(usize, &str, &str, &str, &str); 6] = [
    (34, "persen", "50", "Yatim", SPP),
    (28, "persen", "50", "Anak ustadz", SPP),
    (46, "nominal", "100.000", "Prestasi tahfidz", SPP),
    (65, "nominal", "150.000", "Keluarga kurang mampu", MAKAN),
    (108, "nominal", "50.000", "Bersaudara di pondok", SPP),
    (113, "nominal", "50.000", "Bersaudara di pondok", SPP),
];
/// How many days ahead the bills of a month are made that begins today. Its
/// share must have been paid by now.
const EARLY: i64 = 7;
/// Paid with a wrong amount first. The guardian has no number, so that nobody
/// was told.
const MISTYPED: usize = 10;
// These still have to pay everything.
const WAITING_ONE_CHILD: usize = 6;
const WAITING_TWO_CHILDREN: usize = 115;
const WAITING_AT_OFFICE: usize = 19;
const REJECTED: usize = 102;

fn family(santri: usize) -> usize {
    match santri {
        LAST => FAMILIES,
        // Of a higher class than they are.
        _ if santri >= FAMILIES => (santri - FAMILIES) * 4 + 5,
        _ => santri,
    }
}

/// Whether a guardian agreed to receive messages.
fn agreed(guardian: usize) -> bool {
    guardian < FAMILIES && guardian % 7 != 3
}

/// Free numbers, which nobody can be called on.
fn wa_number(guardian: usize) -> String {
    format!(
        "62800{}",
        (guardian * 7_654_321 + 12_345_678) % 90_000_000 + 10_000_000
    )
}

fn word(list: &str, index: usize) -> &str {
    let count = list.split_whitespace().count();
    list.split_whitespace().nth(index % count).unwrap_or("")
}

/// The name with this number, each one another combination.
fn name(first: &str, second: &str, index: usize) -> String {
    let count = first.split_whitespace().count();
    let second = word(second, index * 7 + index / count);
    format!("{} {second}", word(first, index))
}

fn refused(error: impl Debug) -> anyhow::Error {
    anyhow!("data contoh ditolak: {error:?}")
}

/// A santri as the rest of the data needs them.
struct Child {
    id: i64,
    index: usize,
    guardian: usize,
    guardian_name: String,
    /// The place in the order in which they pay: who is late is so each month.
    rank: usize,
    /// 0 for the first year at the pondok.
    year: usize,
    /// The recorder and the santri's number among those with a halaqah.
    halaqah: Option<(usize, usize)>,
    /// Where the hafalan goes on.
    next: Ayah,
    latest: Option<Range>,
}

#[derive(Clone, Copy, PartialEq)]
enum How {
    Cash,
    Transfer,
    /// A transfer of which the guardian sent a photo.
    Photo,
}

struct Payment {
    child: usize,
    fee: &'static str,
    period: String,
    /// `None` for all that is left.
    amount: Option<i64>,
    how: How,
}

enum What {
    MonthlyBills,
    /// Those of a month that is still to come, made by hand.
    EarlyBills(String),
    RegistrationFee(String),
    Pay(Payment),
    /// A payment with a wrong amount, and its cancellation.
    Mistake(Payment),
    /// What the santri knew before the program was used.
    Known(usize),
    /// With the number of the setoran of this santri.
    New(usize, usize),
    Repeat(usize, usize),
    Recap,
    /// The attendance of a day at all its prayers.
    Prayers,
    Says {
        number: String,
        text: String,
    },
    /// A photo for the first bill that is open, and why it was rejected.
    Photo {
        child: usize,
        by_wa: bool,
        rejected: Option<&'static str>,
    },
}

/// The moment, in minutes after midnight in WIB.
type At = (Date, i64);

fn moment((date, minute): At) -> OffsetDateTime {
    date.midnight().assume_offset(Zone::Wib.offset()) + Duration::minutes(minute)
}

/// Makes a folder with the `data.db` and `uploads/` of the example. All dates
/// follow from `today`, and nothing is dated later. The folder must be new, and
/// is of no use if this fails.
pub async fn build(target: &DataDir, today: Date) -> anyhow::Result<()> {
    boxed(target, today).await
}

/// As in [`crate::server::run`], so that all this is in the program once.
fn boxed<'a>(
    target: &'a DataDir,
    today: Date,
) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + 'a>> {
    Box::pin(build_folder(target, today))
}

async fn build_folder(target: &DataDir, today: Date) -> anyhow::Result<()> {
    fs::create_dir_all(&target.uploads)
        .with_context(|| format!("gagal membuat folder {}", target.uploads.display()))?;
    let pool = db::create_unsafe(target).await?;
    let built = async {
        let mut maker = Maker::begin(&pool, target, today).await?;
        for (at, what) in maker.plan() {
            maker.make(at, what).await?;
        }
        check(&pool).await
    }
    .await;
    pool.close().await;
    built.context("gagal membuat data contoh")
}

async fn check(pool: &SqlitePool) -> anyhow::Result<()> {
    let intact: String = sqlx::query_scalar("PRAGMA integrity_check")
        .fetch_one(pool)
        .await?;
    anyhow::ensure!(intact == "ok", "database contoh rusak: {intact}");
    let lost: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM pragma_foreign_key_check")
        .fetch_one(pool)
        .await?;
    anyhow::ensure!(lost == 0, "database contoh tidak lengkap");
    Ok(())
}

struct Maker {
    state: AppState,
    today: Date,
    /// The first days of this month and the two before it, oldest first.
    months: [Date; 3],
    admin: i64,
    treasurer: i64,
    teachers: Vec<CurrentUser>,
    /// The ids of [`SPP`], [`MAKAN`] and [`DAFTAR_ULANG`].
    fees: [i64; 3],
    types: [i64; 2],
    grades: Vec<i64>,
    children: Vec<Child>,
    /// The latest row of each table that has its time.
    seen: HashMap<&'static str, i64>,
    /// How many messages came in.
    received: u32,
}

/// The first day of the school year that a day is in.
fn school_year(day: Date) -> anyhow::Result<Date> {
    let year = day.year() - i32::from(day.month() < Month::July);
    Ok(Date::from_calendar_date(year, Month::July, 1)?)
}

impl Maker {
    /// Everything that does not happen on a day of its own.
    async fn begin(pool: &SqlitePool, target: &DataDir, today: Date) -> anyhow::Result<Self> {
        let first = today.replace_day(1)?;
        let before =
            |month: Date| anyhow::Ok(month.previous_day().context("tanggal")?.replace_day(1)?);
        let months = [before(before(first)?)?, before(first)?, first];
        let demo = Arc::new(Demo::default());
        let state = AppState {
            pool: pool.clone(),
            data_dir: Arc::new(target.clone()),
            port: config::DEFAULT_PORT,
            setup_code: Arc::new(SetupCode::none()),
            wa: demo.sim.clone(),
            full_backup: Arc::default(),
            lifecycle: Lifecycle::default(),
            tunnel: Arc::default(),
            meta_clicks: Arc::default(),
            demo: Some(demo),
        };
        let mut maker = Self {
            state,
            today,
            months,
            admin: 0,
            treasurer: 0,
            teachers: Vec::new(),
            fees: [0; 3],
            types: [0; 2],
            grades: Vec::new(),
            children: Vec::new(),
            seen: HashMap::new(),
            received: 0,
        };
        let hash = tokio::task::spawn_blocking(|| password::hash(PASSWORD)).await??;
        maker.add_users(&hash).await?;
        maker.add_settings().await?;
        maker.add_santri().await?;
        maker.add_fees().await?;
        let start = db::timestamp(moment((maker.installed(), 9 * 60)))?;
        for column in [
            "pondok_profile SET created_at",
            "users SET created_at",
            "santri SET updated_at = ?1, created_at",
            "bank_accounts SET created_at",
            "fee_types SET created_at",
            "discounts SET created_at",
            "guardians SET opt_in_at = CASE WHEN opt_in_at IS NULL THEN NULL ELSE ?1 END, created_at",
        ] {
            maker
                .run(&format!("UPDATE {column} = ?1"), &start, 0)
                .await?;
        }
        maker.stamp("audit_log", &start).await?;
        Ok(maker)
    }

    /// When the pondok began to use the program.
    fn installed(&self) -> Date {
        self.months[0] - Duration::days(12)
    }

    fn pool(&self) -> &SqlitePool {
        &self.state.pool
    }

    /// Returns how many rows were changed.
    async fn run(&self, sql: &str, text: &str, number: i64) -> anyhow::Result<u64> {
        let done = sqlx::query(AssertSqlSafe(sql.to_owned()))
            .bind(text)
            .bind(number)
            .execute(self.pool())
            .await?;
        Ok(done.rows_affected())
    }

    async fn id(&self, sql: &'static str, about: &str) -> anyhow::Result<i64> {
        let id = sqlx::query_scalar(sql).bind(about).fetch_one(self.pool());
        id.await.with_context(|| format!("{about} tidak ada"))
    }

    async fn add_users(&mut self, hash: &str) -> anyhow::Result<()> {
        let now = db::timestamp(OffsetDateTime::now_utc())?;
        let mut tx = self.pool().begin_with("BEGIN IMMEDIATE").await?;
        // First of all: no database of the demo is without it.
        settings::set_in(&mut tx, KEY, "1").await?;
        sqlx::query(
            "INSERT INTO pondok_profile(id, name, address, created_at) VALUES (1, ?, ?, ?)",
        )
        .bind(PONDOK)
        .bind("Jl. Pesantren No. 1, Desa Sukamaju")
        .bind(&now)
        .execute(&mut *tx)
        .await?;
        // As the setup does: there is nobody yet who could add a user.
        let admin = sqlx::query(
            "INSERT INTO users(username, full_name, password_hash, created_at) VALUES (?, ?, ?, ?)",
        )
        .bind(ACCOUNTS[0].username)
        .bind("Nur Hidayat")
        .bind(hash)
        .bind(&now)
        .execute(&mut *tx)
        .await?
        .last_insert_rowid();
        sqlx::query("INSERT INTO user_roles(user_id, role) VALUES (?, ?)")
            .bind(admin)
            .bind(ACCOUNTS[0].role)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        self.admin = admin;

        let add = async |username, full_name, role| {
            users::create(self.pool(), admin, username, full_name, hash, &[role])
                .await
                .map_err(refused)
        };
        let treasurer = add(ACCOUNTS[1].username, "Nurul Khasanah", Role::Bendahara).await?;
        let mut teachers = Vec::new();
        for (username, full_name) in [(ACCOUNTS[2].username, "Ust. Abdul Karim")]
            .into_iter()
            .chain(TEACHERS)
        {
            teachers.push(CurrentUser {
                id: add(username, full_name, Role::Ustadz).await?,
                username: username.to_owned(),
                full_name: full_name.to_owned(),
                roles: vec![Role::Ustadz],
                attendance: Vec::new(),
            });
        }
        (self.treasurer, self.teachers) = (treasurer, teachers);
        Ok(())
    }

    async fn add_settings(&mut self) -> anyhow::Result<()> {
        let (pool, admin) = (self.pool(), self.admin);
        settings::save_general(pool, admin, 1, Zone::Wib).await?;
        let account = AccountInput::new("Bank Syariah Contoh", ACCOUNT_NUMBER, PONDOK);
        settings::save_account(pool, admin, None, &account.map_err(refused)?)
            .await
            .map_err(refused)?;
        let form = wa_settings::SettingsForm {
            mode: "api".into(),
            token: "TOKEN-CONTOH-MODE-DEMO-0001".into(),
            phone_number_id: "100000000000001".into(),
            waba_id: "100000000000002".into(),
            app_secret: "rahasia-contoh-mode-demo-0001".into(),
            verify_token: "verifikasi-contoh".into(),
            template_lang: "id".into(),
            daily_limit: "250".into(),
            rekap: "mingguan".into(),
            meta_tagihan: "tagihan_bulanan".into(),
            meta_konfirmasi: "konfirmasi_pembayaran".into(),
            meta_ditolak: "bukti_ditolak".into(),
            meta_hafalan: "rekap_hafalan".into(),
            ..Default::default()
        };
        wa_settings::save(pool, admin, form)
            .await
            .map_err(refused)?;
        hafalan_settings::apply_preset(pool, admin, Preset::Dua)
            .await
            .map_err(refused)?;
        hafalan_settings::set_order(pool, admin, Order::Juz30).await?;
        let officer = self.teachers[0].id;
        attendance_settings::save(
            pool,
            admin,
            &attendance_settings::prayers(pool).await?,
            &Part::ALL.map(|part| (officer, part)),
        )
        .await?;
        let types = hafalan_settings::types(pool, false).await?;
        let grades = hafalan_settings::grades(pool, false).await?;
        self.types = [types[0].id, types[1].id];
        self.grades = grades.into_iter().map(|grade| grade.id).collect();
        Ok(())
    }

    async fn add_santri(&mut self) -> anyhow::Result<()> {
        let (pool, admin) = (self.pool(), self.admin);
        let start = school_year(self.today)?;
        // They were gone already when the program came.
        let graduated = school_year(self.installed())?.year();
        for (year, active) in [(start.year() - 1, false), (start.year(), true)] {
            let input = master::Input {
                name: format!("{year}/{}", year + 1),
                start_date: start.replace_year(year)?.to_string(),
                end_date: (start.replace_year(year + 1)? - Duration::DAY).to_string(),
                active,
                ..Default::default()
            };
            master::save(pool, admin, Kind::AcademicYear, None, &input)
                .await
                .map_err(refused)?;
        }
        let mut places = Vec::new();
        for (kind, names) in [
            (MasterKind::Class, &CLASSES[..]),
            (MasterKind::Room, &ROOMS),
            (MasterKind::Halaqah, &HALAQAHS),
        ] {
            let mut ids = Vec::new();
            for (index, &name) in names.iter().enumerate() {
                let teacher = (kind == MasterKind::Halaqah).then(|| self.teachers[index / 2].id);
                let input = master::Input {
                    name: name.to_owned(),
                    ustadz_user_id: teacher,
                    ..Default::default()
                };
                let id = master::save(pool, admin, Kind::Placement(kind), None, &input).await;
                ids.push(id.map_err(refused)?);
            }
            places.push(ids);
        }

        let mut children: Vec<Child> = Vec::new();
        let mut guardians: Vec<(i64, String)> = Vec::new();
        // Of the active santri, those of either sex, and those with a halaqah.
        let (mut active, mut of_sex, mut members) = (0, [0; 2], [0; 2]);
        for index in 0..SANTRI {
            let status = match index {
                _ if GRADUATED.contains(&index) => "lulus",
                _ if LEFT.contains(&index) => "keluar",
                _ => "aktif",
            };
            let here = status == "aktif";
            let girl = (if here { active } else { index }) % 2;
            // Those who left are named after all others.
            let number = if here { of_sex[girl] } else { 60 + index % 40 };
            let year = 2 - usize::min(index / 42, 2);
            let (first, second) = [(BOYS, BOYS_SECOND), (GIRLS, GIRLS_SECOND)][girl];
            let member = here && !matches!(active % 12, 5 | 10);
            let halaqah = girl * 4 + members[girl] % 4;
            let guardian = family(index);
            let entered = match status {
                "lulus" => graduated - 3,
                _ => start.year() - year as i32,
            };
            // By the guardian, so that brothers and sisters are years apart.
            let month = Month::try_from((guardian * 5 % 12 + 1) as u8)?;
            let day = (index * 11 % 28 + 1) as u8;
            let born = Date::from_calendar_date(entered - 12, month, day)?;
            // In July and August the new ones are there since before the school
            // year, as they have bills of three months like all others.
            let entered = start.replace_year(entered)?.min(self.months[0]);
            let input = santri::Input {
                nis: match index {
                    LAST => "12345".to_owned(),
                    _ => (12001 + index).to_string(),
                },
                full_name: name(first, second, number),
                gender: ["L", "P"][girl].to_owned(),
                birth_date: Some(born.to_string()),
                address: Some(format!(
                    "Jl. {} No. {}, Desa {}",
                    word(STREETS, guardian),
                    guardian * 7 % 60 + 1,
                    word(VILLAGES, guardian * 3)
                )),
                class_id: here.then(|| places[0][year * 2 + girl]),
                room_id: here.then(|| places[1][girl * 4 + number % 4]),
                halaqah_id: member.then(|| places[2][halaqah]),
                status: status.to_owned(),
                entry_date: Some(entered.to_string()),
            };
            let id = santri::save(pool, admin, None, &input)
                .await
                .map_err(refused)?;
            let choice = match guardians.get(guardian) {
                Some((id, _)) => Choice::Existing(*id),
                None => self.new_guardian(guardian),
            };
            let relation = match guardian {
                _ if guardian % 20 == 17 => "Wali lain",
                _ if guardian % 5 == 4 => "Ibu",
                _ => "Ayah",
            };
            let added = wali::add(pool, admin, id, &choice, relation, true)
                .await
                .map_err(refused)?;
            if let Choice::New {
                full_name,
                wa_number,
            } = choice
            {
                if agreed(guardian) {
                    let how = ["Formulir pendaftaran santri", "Pertemuan wali santri"];
                    let given = Consent::Given(how[guardian % 3 / 2]);
                    let number = wa_number.as_deref();
                    let id = added.guardian_id;
                    wali::update_with_consent(pool, admin, id, &full_name, number, None, given)
                        .await
                        .map_err(refused)?;
                }
                // NIS 12345 comes last of all, so these are still in order.
                guardians.push((added.guardian_id, full_name));
            }
            if here {
                let teacher = halaqah / 2;
                children.push(Child {
                    id,
                    index,
                    guardian,
                    guardian_name: guardians[guardian].1.clone(),
                    rank: (active * 37 + 6) % 120,
                    year,
                    halaqah: member.then(|| (teacher, members[0] + members[1])),
                    next: quran::first(Order::Juz30),
                    latest: None,
                });
                active += 1;
                of_sex[girl] += 1;
                members[girl] += usize::from(member);
            }
        }
        for (index, santri) in SECOND_CONTACTS.into_iter().enumerate() {
            let mother = Choice::New {
                full_name: name(MOTHERS, MOTHERS_SECOND, 30 + index),
                wa_number: Some(wa_number(FAMILIES + 1 + index)),
            };
            let nis = (12001 + santri).to_string();
            let id = self.id("SELECT id FROM santri WHERE nis = ?", &nis).await?;
            wali::add(pool, admin, id, &mother, "Ibu", false)
                .await
                .map_err(refused)?;
        }
        self.children = children;
        Ok(())
    }

    fn new_guardian(&self, guardian: usize) -> Choice {
        let full_name = match guardian % 5 {
            4 => name(MOTHERS, MOTHERS_SECOND, guardian / 5),
            _ => name(FATHERS, FATHERS_SECOND, guardian),
        };
        let number = !WITHOUT_NUMBER.contains(&guardian);
        Choice::New {
            full_name,
            wa_number: number.then(|| wa_number(guardian)),
        }
    }

    async fn add_fees(&mut self) -> anyhow::Result<()> {
        let (pool, admin) = (self.pool(), self.admin);
        // Billing begins with the first month that is made below.
        let first = self.months[0];
        let start = clock::period_of(first);
        let mut ids = [0; 3];
        for (id, (name, amount, recurrence)) in ids.iter_mut().zip([
            (SPP, "300.000", "bulanan"),
            (MAKAN, "450.000", "bulanan"),
            (DAFTAR_ULANG, "750.000", "sekali"),
        ]) {
            let fee = FeeInput::new(name, amount, recurrence, "", Vec::new(), true);
            *id = fees::save_on(
                pool,
                admin,
                None,
                fee.map_err(refused)?,
                Some(&start),
                first,
            )
            .await
            .map_err(refused)?;
        }
        self.fees = ids;
        for (santri, kind, value, reason, fee) in DISCOUNTS {
            let fee = self.fee(fee).to_string();
            let discount = DiscountInput::new(&fee, kind, value, reason).map_err(refused)?;
            let santri = self.child(santri)?.id;
            fees::save_discount(self.pool(), admin, santri, discount)
                .await
                .map_err(refused)?;
        }
        Ok(())
    }

    fn fee(&self, name: &str) -> i64 {
        match name {
            SPP => self.fees[0],
            MAKAN => self.fees[1],
            _ => self.fees[2],
        }
    }

    fn place(&self, index: usize) -> anyhow::Result<usize> {
        let place = self.children.iter().position(|child| child.index == index);
        place.with_context(|| format!("santri contoh {index} tidak aktif"))
    }

    fn child(&self, index: usize) -> anyhow::Result<&Child> {
        Ok(&self.children[self.place(index)?])
    }

    /// What happens on which day, in order.
    fn plan(&self) -> Vec<(At, What)> {
        let mut plan = Vec::new();
        for (index, month) in self.months.into_iter().enumerate() {
            if month == self.today {
                let early = What::EarlyBills(clock::period_of(month));
                plan.push(((month - Duration::days(EARLY), 7 * 60 + 40), early));
            }
            plan.push(((month, 0), What::MonthlyBills));
            if index == 0 {
                let period = clock::period_of(month);
                plan.push(((month, 7 * 60 + 30), What::RegistrationFee(period)));
            }
        }
        for child in 0..self.children.len() {
            self.plan_payments(child, &mut plan);
            self.plan_setoran(child, &mut plan);
        }
        let monday = i64::from(self.today.weekday().number_days_from_monday());
        plan.push(((self.today - Duration::days(monday), 0), What::Recap));
        for ago in 1..=ATTENDANCE_DAYS {
            plan.push(((self.today - Duration::days(ago), 20 * 60), What::Prayers));
        }
        self.plan_messages(&mut plan);
        // Two things at the same time stay as they were added.
        plan.sort_by_key(|(at, _)| *at);
        plan
    }

    /// When the payer with this rank pays in a month: before today, whose hours
    /// are still to come. If the month only begins today, they have paid ahead.
    fn paid_at(&self, month: Date, rank: usize) -> At {
        let (from, days) = match (self.today - month).whole_days() {
            0 => (month - Duration::days(EARLY), EARLY),
            days => (month, days.min(25)),
        };
        // No number of days divides 29, so that all of them have payers.
        let day = Duration::days(rank as i64 * 29 % days);
        (from + day, 8 * 60 + rank as i64 * 13 % 360)
    }

    fn plan_payments(&self, place: usize, plan: &mut Vec<(At, What)>) {
        let child = &self.children[place];
        let rank = child.rank;
        let how = match rank % 3 {
            0 if rank.is_multiple_of(4) && agreed(child.guardian) => How::Photo,
            0 => How::Transfer,
            _ => How::Cash,
        };
        let mut pay = |(date, minute): At, fee, month, amount, how| {
            let period = clock::period_of(month);
            let payment = Payment {
                child: place,
                fee,
                period,
                amount,
                how,
            };
            plan.push(((date, minute), What::Pay(payment)));
        };
        let [oldest, before, current] = self.months;
        // How many pay everything, and how many of them a month late.
        for (month, payers, late) in [(oldest, 108, 12), (before, 90, 0), (current, 48, 0)] {
            let at = match rank {
                _ if rank < payers - late => self.paid_at(month, rank),
                _ if rank < payers => self.paid_at(before, rank),
                _ if rank < payers + 6 => {
                    pay(
                        self.paid_at(month, rank),
                        SPP,
                        month,
                        Some(150_000),
                        How::Cash,
                    );
                    continue;
                }
                _ => continue,
            };
            // Only what was sent lately is worth a photo.
            let how = match how {
                How::Photo if month != before || rank > 60 => How::Transfer,
                how => how,
            };
            pay(at, SPP, month, None, how);
            let how = if how == How::Photo {
                How::Transfer
            } else {
                how
            };
            pay((at.0, at.1 + 1), MAKAN, month, None, how);
        }
        let (date, minute) = self.paid_at(oldest, rank);
        match rank {
            0..72 => pay((date, minute + 2), DAFTAR_ULANG, oldest, None, How::Cash),
            72..100 => {
                pay(
                    (date, minute + 2),
                    DAFTAR_ULANG,
                    oldest,
                    Some(400_000),
                    How::Cash,
                );
                if rank < 90 {
                    let (date, minute) = self.paid_at(before, rank);
                    pay((date, minute + 2), DAFTAR_ULANG, oldest, None, How::Cash);
                }
            }
            _ => {}
        }
        if child.index == MISTYPED {
            let (date, minute) = self.paid_at(before, rank);
            let payment = Payment {
                child: place,
                fee: SPP,
                period: clock::period_of(before),
                amount: Some(30_000),
                how: How::Cash,
            };
            plan.push(((date, minute - 5), What::Mistake(payment)));
        }
    }

    fn plan_setoran(&self, place: usize, plan: &mut Vec<(At, What)>) {
        let Some((_, member)) = self.children[place].halaqah else {
            return;
        };
        let minute = 5 * 60 + 30 + member as i64 * 7 % 50;
        plan.push((
            (self.today - Duration::days(56), minute),
            What::Known(place),
        ));
        // Five have not come for more than two weeks.
        let since = if member % 21 == 3 { 17 } else { 0 };
        for week in 0..8 {
            for (part, days) in [1, 3, 5].into_iter().enumerate() {
                let ago = week * 7 + days + member as i64 % 3;
                let date = self.today - Duration::days(ago);
                // Fridays are free.
                let date = match date.weekday() {
                    Weekday::Friday => date - Duration::DAY,
                    _ => date,
                };
                let number = (7 - week as usize) * 3 + part;
                let what = match part {
                    1 => What::Repeat(place, number),
                    _ => What::New(place, number),
                };
                if ago >= since && date > self.today - Duration::days(56) {
                    plan.push(((date, minute), what));
                }
            }
        }
    }

    fn plan_messages(&self, plan: &mut Vec<(At, What)>) {
        let mut says = |ago, minute, guardian, text: &str| {
            let (number, text) = (wa_number(guardian), text.to_owned());
            plan.push((
                (self.today - Duration::days(ago), minute),
                What::Says { number, text },
            ));
        };
        for (guardian, ago) in STOPPED.into_iter().zip([20, 9]) {
            says(ago, 20 * 60 + 12, guardian, "BERHENTI");
        }
        // One from the number that is known, one from another.
        says(2, 19 * 60 + 10, 24, "DAFTAR 12025");
        says(1, 20 * 60 + 5, 200, "DAFTAR 12067");
        says(
            1,
            16 * 60 + 20,
            12,
            "Assalamu'alaikum, apakah hari Ahad ini boleh menjenguk anak saya?",
        );
        says(
            1,
            20 * 60 + 40,
            61,
            "Ustadz, jaket anak saya tertinggal di rumah. Bisa dititipkan lewat pos satpam?",
        );
        for (index, ago, minute, by_wa, rejected) in [
            (
                REJECTED,
                5,
                8 * 60,
                true,
                Some("Foto terpotong, nominalnya tidak terlihat"),
            ),
            (WAITING_ONE_CHILD, 2, 10 * 60 + 15, true, None),
            (WAITING_AT_OFFICE, 1, 11 * 60, false, None),
            (WAITING_TWO_CHILDREN, 1, 19 * 60 + 42, true, None),
        ] {
            let place = self.children.iter().position(|child| child.index == index);
            plan.extend(place.map(|child| {
                let photo = What::Photo {
                    child,
                    by_wa,
                    rejected,
                };
                ((self.today - Duration::days(ago), minute), photo)
            }));
        }
    }

    async fn make(&mut self, at: At, what: What) -> anyhow::Result<()> {
        let now = moment(at);
        let time = db::timestamp(now)?;
        // No message comes of these, which are most of all.
        let quiet = matches!(
            what,
            What::Known(_) | What::New(..) | What::Repeat(..) | What::Prayers
        );
        match what {
            What::MonthlyBills => {
                billing::generate_due(self.pool(), at.0).await?;
                self.stamp("bills", &time).await?;
            }
            What::EarlyBills(period) => {
                self.bill_all(SPP, period.clone(), at.0).await?;
                self.bill_all(MAKAN, period, at.0).await?;
                self.stamp("bills", &time).await?;
            }
            What::RegistrationFee(period) => {
                self.bill_all(DAFTAR_ULANG, period, at.0).await?;
                self.stamp("bills", &time).await?;
            }
            What::Pay(payment) if payment.how == How::Photo => {
                self.pay_with_photo(at, payment).await?;
            }
            What::Pay(payment) => {
                self.pay(at, payment).await?;
                self.stamp("payments", &time).await?;
            }
            What::Mistake(payment) => {
                let id = self.pay(at, payment).await?;
                let reason = "Salah ketik nominal, seharusnya Rp 300.000";
                payments::cancel(self.pool(), self.treasurer, id, reason)
                    .await
                    .map_err(refused)?;
                let sql = "UPDATE payments SET cancelled_at = ?1 WHERE id = ?2";
                self.run(sql, &time, id).await?;
                self.stamp("payments", &time).await?;
            }
            What::Known(place) => {
                let note = "Hafalan sebelum dicatat di program";
                for range in self.known(place)? {
                    self.record(at.0, place, 0, range, 1, Some(note)).await?;
                }
                self.stamp("setoran", &time).await?;
            }
            What::New(place, number) => {
                self.new_setoran(at.0, place, number).await?;
                self.stamp("setoran", &time).await?;
            }
            What::Repeat(place, number) => {
                if let Some(latest) = self.children[place].latest {
                    let from = latest.end.ayah.saturating_sub(24).max(1);
                    let start = Ayah {
                        ayah: from,
                        ..latest.end
                    };
                    let range = quran::range(start, latest.end).map_err(refused)?;
                    self.record(at.0, place, 1, range, number % 2, None).await?;
                    self.stamp("setoran", &time).await?;
                }
            }
            What::Prayers => {
                self.take_attendance(at.0).await?;
                self.stamp("attendance_sheets", &time).await?;
                self.run(
                    "UPDATE attendance_sheets SET updated_at = ?1 WHERE held_on = date(?1, '+7 hours')",
                    &time,
                    0,
                )
                .await?;
            }
            What::Recap => {
                notify::hafalan_due(self.pool(), at.0).await?;
            }
            What::Says { number, text } => {
                let message = json!({ "type": "text", "text": { "body": text } });
                self.receive(&number, message, now).await?;
            }
            What::Photo {
                child,
                by_wa,
                rejected,
            } => {
                self.send_photo(at, child, by_wa, rejected).await?;
            }
        }
        if !quiet {
            self.sent(now).await?;
        }
        self.stamp("audit_log", &time).await
    }

    /// Most are there each time. A few are ill for days, and a few often stay
    /// away; one sheet was forgotten.
    async fn take_attendance(&self, date: Date) -> anyhow::Result<()> {
        let officer = CurrentUser {
            attendance: Part::ALL.to_vec(),
            ..self.teachers[0].clone()
        };
        let ago = (self.today - date).whole_days();
        let prayers = attendance_settings::prayers(self.pool()).await?;
        for (number, prayer) in (0i64..).zip(prayers) {
            for part in Part::ALL {
                if ago == 1 && prayer == Prayer::Asar && part == Part::Putri {
                    continue;
                }
                let key = Key { date, prayer, part };
                let sheet = lembar::open(self.pool(), key).await?;
                let marks = (0i64..)
                    .zip(&sheet.lines)
                    .map(|(place, line)| {
                        let status = match place {
                            // Several days in a row, each at another time.
                            _ if part == Part::Putri && (place * 5 + ago) % 28 < 6 => Status::Haid,
                            _ if (place * 11 + ago / 3) % 47 == 0 => Status::Sakit,
                            _ if (place * 7 + ago / 2) % 59 == 0 => Status::Izin,
                            4 | 23 | 41 if (ago * 5 + number + place) % 4 == 0 => Status::Alpa,
                            _ if (place * 13 + ago * 17 + number * 29) % 97 == 0 => Status::Alpa,
                            _ if (place * 19 + ago * 7 + number * 31) % 61 == 0 => Status::Masbuk,
                            _ => Status::Hadir,
                        };
                        (line.santri_id, status)
                    })
                    .collect();
                lembar::save(self.pool(), &officer, key, 0, &marks, date)
                    .await
                    .map_err(refused)?;
            }
        }
        Ok(())
    }

    /// The treasurer bills all santri for a fee.
    async fn bill_all(&self, fee: &str, period: String, today: Date) -> anyhow::Result<()> {
        let spec = GroupSpec {
            fee_type_id: self.fee(fee),
            target: Target::AllActive,
            period,
            gross_amount: None,
            title: None,
        };
        billing::generate_for_on(self.pool(), self.treasurer, spec, today).await?;
        Ok(())
    }

    /// Dates the rows of a table that were added since the last time.
    async fn stamp(&mut self, table: &'static str, time: &str) -> anyhow::Result<()> {
        let seen = self.seen.get(table).copied().unwrap_or(0);
        let sql = format!("UPDATE {table} SET created_at = ?1 WHERE id > ?2");
        let new = self.run(&sql, time, seen).await?;
        // Nothing is ever deleted here, so the ids have no gaps.
        self.seen.insert(table, seen + i64::try_from(new)?);
        Ok(())
    }

    /// Does what the background work does with the messages just queued.
    async fn sent(&self, now: OffsetDateTime) -> anyhow::Result<()> {
        sqlx::query(
            "UPDATE wa_outbox SET status = 'terkirim', attempts = 1, created_at = ?1, \
             queued_at = ?1, next_attempt_at = ?1, first_attempt_at = ?1, sent_at = ?2, \
             wa_message_id = printf('wamid.demo-%032x', id) WHERE status = 'menunggu'",
        )
        .bind(db::timestamp(now)?)
        .bind(db::timestamp(now + Duration::seconds(20))?)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    /// The id of a bill, what is left to pay and its unique code.
    async fn bill(&self, payment: &Payment) -> anyhow::Result<(i64, i64, i64)> {
        let bill = sqlx::query_as(
            "SELECT id, amount - paid_amount, unique_code FROM bills \
             WHERE santri_id = ? AND fee_type_id = ? AND period = ?",
        )
        .bind(self.children[payment.child].id)
        .bind(self.fee(payment.fee))
        .bind(&payment.period);
        Ok(bill.fetch_one(self.pool()).await?)
    }

    async fn pay(&self, (date, _): At, payment: Payment) -> anyhow::Result<i64> {
        let (bill_id, left, code) = self.bill(&payment).await?;
        let (method, rounding_amount) = match payment.how {
            How::Cash => (Method::Tunai, 0),
            How::Transfer | How::Photo => (Method::Transfer, code),
        };
        let new = NewPayment {
            bill_id,
            amount: payment.amount.map_or(left, |amount| amount.min(left)),
            rounding_amount,
            method,
            paid_on: date,
            proof_id: None,
            form_token: None,
            note: payment.amount.map(|_| "Dicicil".to_owned()),
        };
        let mut tx = self.pool().begin_with("BEGIN IMMEDIATE").await?;
        let id = payments::record_in(&mut tx, self.treasurer, new)
            .await
            .map_err(refused)?;
        tx.commit().await?;
        Ok(id)
    }

    /// The guardian sends a photo, which is accepted two hours later.
    async fn pay_with_photo(&mut self, at: At, payment: Payment) -> anyhow::Result<()> {
        let (bill_id, left, code) = self.bill(&payment).await?;
        let proof = self
            .store_photo(at, payment.child, left + code, true, true)
            .await?;
        let acceptance = Acceptance {
            received_amount: left + code,
            santri_id: self.children[payment.child].id,
            allocations: vec![(bill_id, left)],
            leftover: Leftover::Rounding,
            paid_on: Some(at.0),
        };
        transfers::accept_on(self.pool(), self.treasurer, proof, acceptance, at.0)
            .await
            .map_err(refused)?;
        let later = (at.0, at.1 + 120);
        let time = self.decided(later, proof).await?;
        self.stamp("payments", &time).await?;
        self.stamp("audit_log", &time).await?;
        self.sent(moment(later)).await
    }

    async fn decided(&self, at: At, proof: i64) -> anyhow::Result<String> {
        let time = db::timestamp(moment(at))?;
        let sql = "UPDATE transfer_proofs SET decided_at = ?1 WHERE id = ?2";
        self.run(sql, &time, proof).await?;
        Ok(time)
    }

    /// The photo of a transfer for the first open bill of a santri.
    async fn send_photo(
        &mut self,
        at: At,
        child: usize,
        by_wa: bool,
        rejected: Option<&str>,
    ) -> anyhow::Result<()> {
        let amount: i64 = sqlx::query_scalar(
            "SELECT amount - paid_amount + unique_code FROM bills \
             WHERE santri_id = ? AND status IN ('belum', 'sebagian') ORDER BY id LIMIT 1",
        )
        .bind(self.children[child].id)
        .fetch_one(self.pool())
        .await?;
        let whole = rejected.is_none();
        let proof = self.store_photo(at, child, amount, by_wa, whole).await?;
        if let Some(reason) = rejected {
            transfers::reject(self.pool(), self.treasurer, proof, reason)
                .await
                .map_err(refused)?;
            let later = (at.0, at.1 + 95);
            let time = self.decided(later, proof).await?;
            self.stamp("audit_log", &time).await?;
            self.sent(moment(later)).await?;
        }
        Ok(())
    }

    /// Returns the id of the proof. The amount is missing on a photo that is not
    /// `whole`.
    async fn store_photo(
        &mut self,
        at: At,
        child: usize,
        amount: i64,
        by_wa: bool,
        whole: bool,
    ) -> anyhow::Result<i64> {
        let now = moment(at);
        let time = db::timestamp(now)?;
        let child = &self.children[child];
        // Photographed a few minutes after the transfer.
        let clock = format!("{:02}:{:02}", (at.1 - 7) / 60, (at.1 - 7) % 60);
        let date = date_label(&at.0.to_string());
        let photo = photo::transfer(&date, &clock, &child.guardian_name, whole.then_some(amount));
        let (santri, guardian) = (child.id, child.guardian);
        if by_wa {
            let demo = self.state.demo.as_ref().context("bukan demo")?;
            let media = demo.sim.put_photo(photo);
            let message = json!({ "type": "image", "image": { "id": media } });
            self.receive(&wa_number(guardian), message, now).await?;
        } else {
            let sender = Some(self.treasurer);
            transfers::store_proof(&self.state, sender, Some(santri), None, "manual", &photo)
                .await
                .map_err(refused)?;
        }
        let before = self.seen.get("transfer_proofs").copied();
        self.stamp("transfer_proofs", &time).await?;
        self.stamp("audit_log", &time).await?;
        self.sent(now).await?;
        let proof = self.seen.get("transfer_proofs").copied();
        proof
            .filter(|_| proof > before.or(Some(0)))
            .context("foto contoh tidak tersimpan")
    }

    /// Handles a message to the pondok, as if Meta had passed it on.
    async fn receive(
        &mut self,
        from: &str,
        mut message: Value,
        now: OffsetDateTime,
    ) -> anyhow::Result<()> {
        self.received += 1;
        message["id"] = format!("wamid.demo-masuk-{:04}", self.received).into();
        message["from"] = from.into();
        let payload = json!({
            "entry": [{ "changes": [{ "value": { "messages": [message] } }] }]
        });
        webhook::handle_payload(&self.state, &payload, now).await
    }

    /// The more years at the pondok, the more. Sets where to go on.
    fn known(&mut self, place: usize) -> anyhow::Result<Vec<Range>> {
        let child = &mut self.children[place];
        let member = child.halaqah.map_or(0, |(_, member)| member) as u16;
        let last_juz = ((78, 1), (114, 6));
        let known = match child.year {
            0 => vec![((100 - (member % 9) as u8, 1), (114, 6))],
            1 => vec![last_juz, ((2, 1), (2, 30 + member * 7 % 200))],
            _ => vec![last_juz, ((2, 1), (3, 20 + member * 5 % 160))],
        };
        let mut ranges = Vec::new();
        for (from, to) in known {
            let [start, end] = [from, to].map(|(surah, ayah)| Ayah { surah, ayah });
            ranges.push(quran::range(start, end).map_err(refused)?);
        }
        child.latest = ranges.last().copied();
        let next = child
            .latest
            .and_then(|range| quran::next_after_range(Order::Juz30, &range));
        child.next = next.context("hafalan contoh sudah selesai")?;
        Ok(ranges)
    }

    /// The next ayat of a santri, up to the end of the surah. Some have to say
    /// them again the next time.
    async fn new_setoran(&mut self, date: Date, place: usize, number: usize) -> anyhow::Result<()> {
        let child = &self.children[place];
        let member = child.halaqah.map_or(0, |(_, member)| member);
        let start = child.next;
        let ayat = quran::surah(start.surah).context("surah tidak ada")?.ayat;
        let end = start.ayah + 4 + (member % 7) as u16;
        // No two or three ayat are left for another day.
        let end = if end + 3 >= ayat { ayat } else { end };
        let range = quran::range(start, Ayah { ayah: end, ..start }).map_err(refused)?;
        let (grade, note) = match (member * 5 + number * 7) % 17 {
            0 => (3, Some("Belum lancar, diulang lagi")),
            1 => (2, Some("Perhatikan panjang pendeknya")),
            2 | 3 => (2, None),
            4..=10 => (1, None),
            _ => (0, None),
        };
        self.record(date, place, 0, range, grade, note).await?;
        if grade != 3 {
            let child = &mut self.children[place];
            let next = quran::next_after_range(Order::Juz30, &range);
            child.next = next.context("hafalan contoh sudah selesai")?;
            child.latest = Some(range);
        }
        Ok(())
    }

    async fn record(
        &self,
        date: Date,
        place: usize,
        kind: usize,
        range: Range,
        grade: usize,
        note: Option<&str>,
    ) -> anyhow::Result<()> {
        let child = &self.children[place];
        let (teacher, _) = child.halaqah.context("santri contoh tanpa halaqah")?;
        let new = NewSetoran {
            santri_id: child.id,
            recorded_on: date,
            type_id: self.types[kind],
            range,
            grade_id: self.grades[grade],
            note: note.map(str::to_owned),
            form_token: None,
        };
        setoran::record_on(self.pool(), &self.teachers[teacher], new, date)
            .await
            .map_err(refused)?;
        Ok(())
    }
}
