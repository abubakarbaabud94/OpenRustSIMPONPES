mod common;

use common::TestApp;
use openrustsimponpes::auth::{CurrentUser, Role};
use openrustsimponpes::error::AppError;
use openrustsimponpes::finance::clock::{self, Zone};
use openrustsimponpes::finance::money::{format_number, format_rupiah, parse_rupiah, terbilang};
use openrustsimponpes::finance::{require_finance, settings};
use time::format_description::well_known::Rfc3339;
use time::{OffsetDateTime, UtcOffset};

const MALFORMED: &str = "Tulis nominal dalam rupiah tanpa koma, contoh 150.000";
const NOT_POSITIVE: &str = "Nominal harus lebih dari 0";
const TOO_LARGE: &str = "Nominal terlalu besar";

#[test]
fn formats_rupiah() {
    for (amount, expected) in [
        (0, "Rp 0"),
        (500, "Rp 500"),
        (1000, "Rp 1.000"),
        (1_250_000, "Rp 1.250.000"),
        (1_000_000_000, "Rp 1.000.000.000"),
    ] {
        assert_eq!(format_rupiah(amount), expected);
    }
    assert_eq!(format_number(1_250_000), "1.250.000");
}

#[test]
fn parses_indonesian_amounts() {
    for input in [
        "1500000",
        "1.500.000",
        "Rp 1.500.000",
        "Rp1.500.000",
        " 1 500 000 ",
    ] {
        assert_eq!(parse_rupiah(input), Ok(1_500_000), "{input:?}");
    }
    assert_eq!(parse_rupiah("1.000.000.000"), Ok(1_000_000_000));
    assert_eq!(parse_rupiah("1"), Ok(1));
}

#[test]
fn rejects_ambiguous_amounts() {
    for input in [
        "1,5jt",
        "150.000,00",
        "1,500,000",
        "15.00",
        "abc",
        "",
        "1.50.000",
        "1500.000",
        "0.500",
        ".500",
        "500.",
        "1..000",
        "Rp",
        "+500",
        "-abc",
        "--5",
        "1e6",
        "１５０",
    ] {
        assert_eq!(parse_rupiah(input), Err(MALFORMED), "{input:?}");
    }
    for input in ["0", "-5000", "Rp 0", "-1.000"] {
        assert_eq!(parse_rupiah(input), Err(NOT_POSITIVE), "{input:?}");
    }
    for input in ["1.000.000.001", "1000000001", "99999999999999999999999999"] {
        assert_eq!(parse_rupiah(input), Err(TOO_LARGE), "{input:?}");
    }
}

#[test]
fn terbilang_examples() {
    for (amount, expected) in [
        (0, "nol rupiah"),
        (1, "satu rupiah"),
        (10, "sepuluh rupiah"),
        (11, "sebelas rupiah"),
        (15, "lima belas rupiah"),
        (21, "dua puluh satu rupiah"),
        (100, "seratus rupiah"),
        (111, "seratus sebelas rupiah"),
        (200, "dua ratus rupiah"),
        (1000, "seribu rupiah"),
        (1001, "seribu satu rupiah"),
        (21_000, "dua puluh satu ribu rupiah"),
        (101_000, "seratus satu ribu rupiah"),
        (1_001_000, "satu juta seribu rupiah"),
        (1_250_000, "satu juta dua ratus lima puluh ribu rupiah"),
        (1_000_000_000, "satu miliar rupiah"),
        (
            999_999_999_999,
            "sembilan ratus sembilan puluh sembilan miliar \
             sembilan ratus sembilan puluh sembilan juta \
             sembilan ratus sembilan puluh sembilan ribu \
             sembilan ratus sembilan puluh sembilan rupiah",
        ),
    ] {
        assert_eq!(terbilang(amount), expected);
    }
}

fn utc(value: &str) -> OffsetDateTime {
    OffsetDateTime::parse(value, &Rfc3339).expect("timestamp")
}

#[test]
fn zone_dates() {
    let late = utc("2027-01-31T17:30:00Z");
    assert_eq!(
        clock::local_date_of(late, Zone::Wib).to_string(),
        "2027-02-01"
    );
    assert_eq!(
        clock::local_date_of(late, Zone::Wita).to_string(),
        "2027-02-01"
    );
    let early = utc("2027-01-31T16:30:00Z");
    assert_eq!(
        clock::local_date_of(early, Zone::Wib).to_string(),
        "2027-01-31"
    );
    assert_eq!(
        clock::local_date_of(early, Zone::Wita).to_string(),
        "2027-02-01"
    );
    // The input's own offset must not matter.
    let shifted = late.to_offset(UtcOffset::from_hms(-10, 0, 0).expect("offset"));
    assert_eq!(
        clock::local_date_of(shifted, Zone::Wib).to_string(),
        "2027-02-01"
    );
}

#[test]
fn zones() {
    for (zone, name, hours) in [
        (Zone::Wib, "WIB", 7),
        (Zone::Wita, "WITA", 8),
        (Zone::Wit, "WIT", 9),
    ] {
        assert_eq!(zone.as_str(), name);
        assert_eq!(name.parse::<Zone>().expect("zone"), zone);
        assert_eq!(zone.offset().whole_hours(), hours);
    }
    assert!("wib".parse::<Zone>().is_err());
}

#[test]
fn local_today_uses_zone_offset() {
    let before = clock::local_date_of(OffsetDateTime::now_utc(), Zone::Wit);
    let today = clock::local_today(Zone::Wit);
    let after = clock::local_date_of(OffsetDateTime::now_utc(), Zone::Wit);
    assert!(today == before || today == after);
}

#[test]
fn period_helpers() {
    let date = clock::local_date_of(utc("2027-01-15T00:00:00Z"), Zone::Wib);
    assert_eq!(clock::period_of(date), "2027-01");
    assert_eq!(clock::period_label("2027-01"), "Januari 2027");
    assert_eq!(clock::period_label("2027-08"), "Agustus 2027");
    assert_eq!(clock::period_label("2027-12"), "Desember 2027");
    assert_eq!(clock::next_period("2027-01"), "2027-02");
    assert_eq!(clock::next_period("2027-12"), "2028-01");
    // Anything that is not a period comes back unchanged.
    for bad in ["", "2027-13", "2027-00", "2027-1", "2027-01-01", "abcd-ef"] {
        assert_eq!(clock::period_label(bad), bad);
        assert_eq!(clock::next_period(bad), bad);
    }
}

#[tokio::test]
async fn migration_creates_finance_tables() {
    let app = TestApp::new().await;
    let pool = &app.state.pool;
    for table in [
        "app_settings",
        "bank_accounts",
        "fee_types",
        "fee_type_classes",
        "discounts",
        "bills",
        "transfer_proofs",
        "payments",
        "refunds",
    ] {
        let found: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?",
        )
        .bind(table)
        .fetch_one(pool)
        .await
        .expect("query");
        assert_eq!(found, 1, "table {table}");
    }

    // `open_bill_code` is unique, but only among open bills.
    let (unique, partial): (i64, i64) = sqlx::query_as(
        "SELECT \"unique\", partial FROM pragma_index_list('bills') WHERE name = 'open_bill_code'",
    )
    .fetch_one(pool)
    .await
    .expect("open_bill_code");
    assert_eq!((unique, partial), (1, 1));
    // One bill per santri, fee type and period, not counting cancelled ones.
    let (unique, partial): (i64, i64) = sqlx::query_as(
        "SELECT \"unique\", partial FROM pragma_index_list('bills') \
         WHERE name = 'one_bill_per_period'",
    )
    .fetch_one(pool)
    .await
    .expect("one_bill_per_period");
    assert_eq!((unique, partial), (1, 1));

    let santri = app.create_santri("001", "Ahmad", "L", None).await;
    sqlx::query(
        "INSERT INTO fee_types(id, name, default_amount, recurrence, created_at) \
         VALUES (1, 'SPP', 100000, 'bulanan', '2027-01-01T00:00:00Z')",
    )
    .execute(pool)
    .await
    .expect("fee type");
    let insert = async |period: &str, status: &str| {
        sqlx::query(
            "INSERT INTO bills(santri_id, fee_type_id, period, title, gross_amount, amount, \
             status, unique_code, source, created_at) \
             VALUES (?, 1, ?, 'SPP', 100000, 100000, ?, 7, 'manual', '2027-01-01T00:00:00Z')",
        )
        .bind(santri)
        .bind(period)
        .bind(status)
        .execute(pool)
        .await
    };
    insert("2027-01", "belum").await.expect("first open bill");
    assert!(insert("2027-02", "sebagian").await.is_err());
    insert("2027-03", "lunas").await.expect("closed bill");
    insert("2027-04", "batal").await.expect("cancelled bill");
}

#[tokio::test]
async fn settings_defaults() {
    let app = TestApp::new().await;
    let pool = &app.state.pool;
    assert_eq!(settings::get(pool, "zone").await.expect("get"), None);
    assert_eq!(settings::zone(pool).await.expect("zone"), Zone::Wib);
    assert_eq!(settings::billing_day(pool).await.expect("day"), 1);
}

#[tokio::test]
async fn settings_are_stored_and_invalid_values_fall_back() {
    let app = TestApp::new().await;
    let pool = &app.state.pool;
    let set = async |key: &str, value: &str| {
        let mut conn = pool.acquire().await.expect("connection");
        settings::set_in(&mut conn, key, value).await.expect("set");
    };

    set("zone", "WITA").await;
    set("billing_day", "10").await;
    assert_eq!(
        settings::get(pool, "zone").await.expect("get").as_deref(),
        Some("WITA")
    );
    assert_eq!(settings::zone(pool).await.expect("zone"), Zone::Wita);
    assert_eq!(settings::billing_day(pool).await.expect("day"), 10);

    set("zone", "WIT").await; // overwrites
    assert_eq!(settings::zone(pool).await.expect("zone"), Zone::Wit);

    set("zone", "GMT").await;
    assert_eq!(settings::zone(pool).await.expect("zone"), Zone::Wib);
    for bad in ["0", "29", "-1", "abc", "300"] {
        set("billing_day", bad).await;
        assert_eq!(settings::billing_day(pool).await.expect("day"), 1, "{bad}");
    }
    set("billing_day", "28").await;
    assert_eq!(settings::billing_day(pool).await.expect("day"), 28);
}

#[test]
fn require_finance_allows_admin_and_bendahara_only() {
    let user = |roles: &[Role]| CurrentUser {
        attendance: Vec::new(),
        id: 1,
        username: "u".into(),
        full_name: "U".into(),
        roles: roles.to_vec(),
    };
    assert!(require_finance(&user(&[Role::Admin])).is_ok());
    assert!(require_finance(&user(&[Role::Bendahara])).is_ok());
    assert!(require_finance(&user(&[Role::Ustadz, Role::Bendahara])).is_ok());
    for roles in [&[Role::Ustadz][..], &[]] {
        assert!(matches!(
            require_finance(&user(roles)),
            Err(AppError::Forbidden)
        ));
    }
}

#[tokio::test]
async fn finance_test_helpers() {
    let app = TestApp::new().await;
    let first = app.create_santri("001", "Ahmad", "L", Some("7A")).await;
    let second = app.create_santri("002", "Aisyah", "P", Some("7A")).await;
    let third = app.create_santri("003", "Umar", "L", None).await;
    let classes: Vec<(i64, Option<String>)> = sqlx::query_as(
        "SELECT s.id, c.name FROM santri s LEFT JOIN classes c ON c.id = s.class_id \
         ORDER BY s.id",
    )
    .fetch_all(&app.state.pool)
    .await
    .expect("santri");
    let class = Some("7A".to_owned());
    assert_eq!(
        classes,
        [(first, class.clone()), (second, class), (third, None)]
    );

    let user = app.login_as_bendahara().await;
    let roles: Vec<String> = sqlx::query_scalar("SELECT role FROM user_roles WHERE user_id = ?")
        .bind(user)
        .fetch_all(&app.state.pool)
        .await
        .expect("roles");
    assert_eq!(roles, ["bendahara"]);
    assert_eq!(app.get("/").await.status, 200);
}
