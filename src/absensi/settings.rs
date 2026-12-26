//! Which prayers are taken, and by whom.

use serde_json::json;
use sqlx::SqlitePool;

use super::{Part, Prayer};
use crate::auth::Role;
use crate::finance::settings as app_settings;
use crate::{audit, users};

const PRAYERS_KEY: &str = "attendance_prayers";
const DEFAULT_PRAYERS: [Prayer; 5] = [
    Prayer::Subuh,
    Prayer::Zuhur,
    Prayer::Asar,
    Prayer::Magrib,
    Prayer::Isya,
];

/// The prayers taken, in the order of a day; the five obligatory ones when not
/// set or invalid.
pub async fn prayers(pool: &SqlitePool) -> anyhow::Result<Vec<Prayer>> {
    let stored = app_settings::get(pool, PRAYERS_KEY)
        .await?
        .unwrap_or_default();
    let chosen: Vec<Prayer> = Prayer::ALL
        .into_iter()
        .filter(|prayer| stored.split(',').any(|item| item == prayer.as_str()))
        .collect();
    Ok(if chosen.is_empty() {
        DEFAULT_PRAYERS.to_vec()
    } else {
        chosen
    })
}

/// The parts that a user may take: both for an admin, those they were appointed
/// for as long as they are an ustadz.
pub async fn parts_of(
    pool: &SqlitePool,
    user_id: i64,
    roles: &[Role],
) -> anyhow::Result<Vec<Part>> {
    if roles.contains(&Role::Admin) {
        return Ok(Part::ALL.to_vec());
    }
    if !roles.contains(&Role::Ustadz) {
        return Ok(Vec::new());
    }
    let parts: Vec<String> =
        sqlx::query_scalar("SELECT part FROM attendance_officers WHERE user_id = ? ORDER BY part")
            .bind(user_id)
            .fetch_all(pool)
            .await?;
    Ok(parts
        .iter()
        .filter_map(|part| Part::from_db(part))
        .collect())
}

/// An ustadz who can be appointed.
pub struct Officer {
    pub id: i64,
    pub name: String,
    pub parts: Vec<Part>,
}

/// All active ustadz.
pub async fn officers(pool: &SqlitePool) -> anyhow::Result<Vec<Officer>> {
    let mut found = Vec::new();
    for (id, name) in users::list_ustadz(pool).await? {
        found.push(Officer {
            id,
            name,
            parts: parts_of(pool, id, &[Role::Ustadz]).await?,
        });
    }
    Ok(found)
}

/// Stores the prayers (at least one) and the officers, in place of all those
/// before. Whoever is not an active ustadz is left out.
pub async fn save(
    pool: &SqlitePool,
    actor: i64,
    prayers: &[Prayer],
    officers: &[(i64, Part)],
) -> anyhow::Result<()> {
    anyhow::ensure!(!prayers.is_empty(), "no prayer chosen");
    let allowed = users::list_ustadz(pool).await?;
    let officers: Vec<(i64, Part)> = officers
        .iter()
        .copied()
        .filter(|(id, _)| allowed.iter().any(|(known, _)| known == id))
        .collect();
    let names: Vec<&str> = prayers.iter().map(|prayer| prayer.as_str()).collect();
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    app_settings::set_in(&mut tx, PRAYERS_KEY, &names.join(",")).await?;
    sqlx::query("DELETE FROM attendance_officers")
        .execute(&mut *tx)
        .await?;
    for (id, part) in &officers {
        sqlx::query("INSERT OR IGNORE INTO attendance_officers(user_id, part) VALUES (?, ?)")
            .bind(id)
            .bind(part.as_str())
            .execute(&mut *tx)
            .await?;
    }
    let of = |part| -> Vec<i64> {
        officers
            .iter()
            .filter(|(_, of)| *of == part)
            .map(|(id, _)| *id)
            .collect()
    };
    let detail = json!({
        "prayers": names,
        "putra": of(Part::Putra),
        "putri": of(Part::Putri),
    });
    let entity = "attendance_settings";
    audit::log(&mut *tx, Some(actor), "update", entity, None, detail).await?;
    tx.commit().await?;
    Ok(())
}
