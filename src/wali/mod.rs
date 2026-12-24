//! Guardians (wali) and their links to santri. A santri with guardians has one
//! primary contact among them.
//!
//! [`create`] and [`attach`] write no activity log entry: the caller logs the
//! whole operation. The changes made through the pages are logged here, in the
//! same transaction.

pub mod phone;
pub mod routes;

use anyhow::ensure;
use serde_json::json;
use sqlx::{AssertSqlSafe, SqliteConnection, SqlitePool};
use time::OffsetDateTime;

use crate::wa::outbox::{self, NoReplies};
use crate::{audit, db};

const ENTITY: &str = "guardian";

/// The values of `santri_guardians.relation`.
pub const RELATIONS: [&str; 3] = ["Ayah", "Ibu", "Wali lain"];

/// How many guardians [`search`] returns at most.
const SEARCH_LIMIT: u32 = 20;

const SELECT: &str = "SELECT g.id, g.full_name, g.wa_number, g.wa_status, g.opt_in_method, \
    g.opt_in_at, g.created_at FROM guardians g";

/// The method stored for those who asked through WhatsApp.
pub const METHOD_DAFTAR: &str = "WhatsApp: DAFTAR";
/// The longest description of how a consent was given, in characters.
const MAX_METHOD_CHARS: usize = 100;

/// A `wa_status` in words.
pub fn wa_status_label(status: &str) -> &str {
    match status {
        "belum" => "Belum terdaftar",
        "menunggu" => "Menunggu",
        "terdaftar" => "Terdaftar",
        "berhenti" => "Berhenti",
        other => other,
    }
}

/// What the edit form says about the consent to receive WhatsApp messages.
#[derive(Debug, Clone, Copy)]
pub enum Consent<'a> {
    /// The form did not ask.
    Unchanged,
    /// The box and method were left as the form showed them, which says
    /// nothing about what is stored now.
    Kept { ticked: bool },
    /// The box is not ticked.
    Withdrawn,
    /// The box is ticked, with how the guardian agreed.
    Given(&'a str),
}

/// One row of `guardians`.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Guardian {
    pub id: i64,
    pub full_name: String,
    /// As returned by [`phone::normalize`].
    pub wa_number: Option<String>,
    pub wa_status: String,
    pub opt_in_method: Option<String>,
    pub opt_in_at: Option<String>,
    pub created_at: String,
}

/// A guardian as linked to one santri.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Linked {
    pub id: i64,
    pub full_name: String,
    pub wa_number: Option<String>,
    pub wa_status: String,
    pub relation: String,
    pub is_primary: bool,
}

impl Linked {
    pub fn wa_status_label(&self) -> &str {
        wa_status_label(&self.wa_status)
    }
}

/// Which guardian to link to a santri.
#[derive(Debug, Clone)]
pub enum Choice {
    Existing(i64),
    /// A new one, unless the number already belongs to a guardian, who is then
    /// linked instead.
    New {
        full_name: String,
        /// Already normalized.
        wa_number: Option<String>,
    },
}

/// What [`add`] did.
#[derive(Debug, Clone, Copy)]
pub struct Added {
    pub guardian_id: i64,
    /// `false` if the guardian was already linked to the santri.
    pub linked: bool,
    /// Whether a new guardian was asked for but the number was already known.
    pub known_number: bool,
}

/// Why a change was refused.
#[derive(Debug)]
pub enum ChangeError {
    /// No such santri, guardian or link between them.
    NotFound,
    UnknownGuardian,
    WaTaken,
    /// A consent without a number to send to.
    NumberNeeded,
    MethodNeeded,
    MethodTooLong,
    /// The stored consent ended, so it cannot simply be saved again.
    NewMethodNeeded,
    /// The box is ticked with the method given for another number.
    NumberChanged,
    /// The number is no longer the one the form showed.
    Stale,
    Internal(anyhow::Error),
}

impl From<sqlx::Error> for ChangeError {
    fn from(error: sqlx::Error) -> Self {
        // The number is the only unique column that can clash here.
        match error.as_database_error() {
            Some(db) if db.is_unique_violation() => ChangeError::WaTaken,
            _ => ChangeError::Internal(error.into()),
        }
    }
}

impl From<anyhow::Error> for ChangeError {
    fn from(error: anyhow::Error) -> Self {
        ChangeError::Internal(error)
    }
}

pub async fn find(pool: &SqlitePool, id: i64) -> anyhow::Result<Option<Guardian>> {
    let sql = format!("{SELECT} WHERE g.id = ?");
    Ok(sqlx::query_as(AssertSqlSafe(sql))
        .bind(id)
        .fetch_optional(pool)
        .await?)
}

/// The guardian with this number, which must be normalized already.
pub async fn find_by_wa(pool: &SqlitePool, wa: &str) -> anyhow::Result<Option<Guardian>> {
    find_by_wa_in(&mut *pool.acquire().await?, wa).await
}

/// [`find_by_wa`] as part of the caller's transaction.
pub async fn find_by_wa_in(
    conn: &mut SqliteConnection,
    wa: &str,
) -> anyhow::Result<Option<Guardian>> {
    let sql = format!("{SELECT} WHERE g.wa_number = ?");
    Ok(sqlx::query_as(AssertSqlSafe(sql))
        .bind(wa)
        .fetch_optional(conn)
        .await?)
}

/// Guardians whose name or number contains `q`. The number may be typed in any
/// of the forms that [`phone::normalize`] accepts.
pub async fn search(pool: &SqlitePool, q: &str) -> anyhow::Result<Vec<Guardian>> {
    let q = q.trim();
    if q.is_empty() {
        return Ok(Vec::new());
    }
    // Both as typed and as stored: `0812` is stored as `62812`, but `890` may
    // be from the middle of a number.
    let pattern = |digits: String| {
        (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
            .then(|| format!("%{digits}%"))
    };
    let typed = pattern(phone::compact(q).trim_start_matches('+').to_owned());
    let stored = pattern(phone::to_international(q));
    // `instr` takes the text literally, unlike `LIKE`.
    let sql = format!(
        "{SELECT} WHERE instr(lower(g.full_name), lower(?)) > 0 OR g.wa_number LIKE ? \
         OR g.wa_number LIKE ? ORDER BY g.full_name COLLATE NOCASE, g.id LIMIT {SEARCH_LIMIT}"
    );
    Ok(sqlx::query_as(AssertSqlSafe(sql))
        .bind(q)
        .bind(typed)
        .bind(stored)
        .fetch_all(pool)
        .await?)
}

/// The guardians of a santri, the primary contact first, then as linked.
pub async fn list_for(pool: &SqlitePool, santri_id: i64) -> anyhow::Result<Vec<Linked>> {
    Ok(sqlx::query_as(
        "SELECT g.id, g.full_name, g.wa_number, g.wa_status, sg.relation, sg.is_primary \
         FROM santri_guardians sg JOIN guardians g ON g.id = sg.guardian_id \
         WHERE sg.santri_id = ? ORDER BY sg.is_primary DESC, sg.rowid",
    )
    .bind(santri_id)
    .fetch_all(pool)
    .await?)
}

/// Adds a guardian and returns the id. `wa_number` must be normalized already,
/// and not in use: see [`find_by_wa`].
pub async fn create(
    pool: &SqlitePool,
    full_name: &str,
    wa_number: Option<&str>,
) -> anyhow::Result<i64> {
    create_in(&mut *pool.acquire().await?, full_name, wa_number).await
}

/// [`create`] as part of the caller's transaction.
pub async fn create_in(
    conn: &mut SqliteConnection,
    full_name: &str,
    wa_number: Option<&str>,
) -> anyhow::Result<i64> {
    let result =
        sqlx::query("INSERT INTO guardians(full_name, wa_number, created_at) VALUES (?, ?, ?)")
            .bind(full_name)
            .bind(wa_number)
            .bind(db::timestamp(OffsetDateTime::now_utc())?)
            .execute(conn)
            .await?;
    Ok(result.last_insert_rowid())
}

/// Links a guardian to a santri, see [`attach_in`].
pub async fn attach(
    pool: &SqlitePool,
    santri_id: i64,
    guardian_id: i64,
    relation: &str,
    is_primary: bool,
) -> anyhow::Result<bool> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let linked = attach_in(&mut tx, santri_id, guardian_id, relation, is_primary).await?;
    tx.commit().await?;
    Ok(linked)
}

/// Links a guardian to a santri as part of the caller's transaction, which
/// should be started with `BEGIN IMMEDIATE`. The guardian becomes the primary
/// contact if asked to, or if the santri has none. Returns `false` if the two
/// are linked already: the relation then stays, but the guardian still becomes
/// the primary contact if asked to.
pub async fn attach_in(
    conn: &mut SqliteConnection,
    santri_id: i64,
    guardian_id: i64,
    relation: &str,
    is_primary: bool,
) -> anyhow::Result<bool> {
    ensure!(RELATIONS.contains(&relation), "Hubungan wali tidak dikenal");
    if primary_flag(conn, santri_id, guardian_id).await?.is_some() {
        if is_primary {
            mark_primary(conn, santri_id, guardian_id).await?;
        }
        return Ok(false);
    }
    let primary = if is_primary {
        // Before the insert: there is never room for a second primary contact.
        clear_primary(conn, santri_id).await?;
        true
    } else {
        !has_primary(conn, santri_id).await?
    };
    sqlx::query(
        "INSERT INTO santri_guardians(santri_id, guardian_id, relation, is_primary) \
         VALUES (?, ?, ?, ?)",
    )
    .bind(santri_id)
    .bind(guardian_id)
    .bind(relation)
    .bind(primary)
    .execute(conn)
    .await?;
    Ok(true)
}

/// Whether the guardian is the primary contact of the santri; `None` if the two
/// are not linked.
async fn primary_flag(
    conn: &mut SqliteConnection,
    santri_id: i64,
    guardian_id: i64,
) -> anyhow::Result<Option<bool>> {
    Ok(sqlx::query_scalar(
        "SELECT is_primary FROM santri_guardians WHERE santri_id = ? AND guardian_id = ?",
    )
    .bind(santri_id)
    .bind(guardian_id)
    .fetch_optional(conn)
    .await?)
}

async fn has_primary(conn: &mut SqliteConnection, santri_id: i64) -> anyhow::Result<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM santri_guardians WHERE santri_id = ? AND is_primary = 1)",
    )
    .bind(santri_id)
    .fetch_one(conn)
    .await?)
}

async fn clear_primary(conn: &mut SqliteConnection, santri_id: i64) -> anyhow::Result<()> {
    sqlx::query("UPDATE santri_guardians SET is_primary = 0 WHERE santri_id = ?")
        .bind(santri_id)
        .execute(conn)
        .await?;
    Ok(())
}

async fn mark_primary(
    conn: &mut SqliteConnection,
    santri_id: i64,
    guardian_id: i64,
) -> anyhow::Result<()> {
    clear_primary(conn, santri_id).await?;
    sqlx::query(
        "UPDATE santri_guardians SET is_primary = 1 WHERE santri_id = ? AND guardian_id = ?",
    )
    .bind(santri_id)
    .bind(guardian_id)
    .execute(conn)
    .await?;
    Ok(())
}

/// Creates the guardian if needed and links them to the santri.
pub async fn add(
    pool: &SqlitePool,
    actor: i64,
    santri_id: i64,
    choice: &Choice,
    relation: &str,
    is_primary: bool,
) -> Result<Added, ChangeError> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let santri: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM santri WHERE id = ?)")
        .bind(santri_id)
        .fetch_one(&mut *tx)
        .await?;
    if !santri {
        return Err(ChangeError::NotFound);
    }
    let (guardian_id, known_number) = match choice {
        Choice::Existing(id) => {
            let found: bool =
                sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM guardians WHERE id = ?)")
                    .bind(id)
                    .fetch_one(&mut *tx)
                    .await?;
            if !found {
                return Err(ChangeError::UnknownGuardian);
            }
            (*id, false)
        }
        Choice::New {
            full_name,
            wa_number,
        } => {
            let known = match wa_number {
                Some(wa) => find_by_wa_in(&mut tx, wa).await?,
                None => None,
            };
            match known {
                Some(guardian) => (guardian.id, true),
                None => {
                    let id = create_in(&mut tx, full_name, wa_number.as_deref()).await?;
                    let detail = json!({ "full_name": full_name, "wa_number": wa_number });
                    audit::log(&mut *tx, Some(actor), "create", ENTITY, Some(id), detail).await?;
                    (id, false)
                }
            }
        }
    };
    let linked = link_in(&mut tx, actor, santri_id, guardian_id, relation, is_primary).await?;
    tx.commit().await?;
    Ok(Added {
        guardian_id,
        linked,
        known_number,
    })
}

/// [`attach_in`], logged.
pub async fn link_in(
    conn: &mut SqliteConnection,
    actor: i64,
    santri_id: i64,
    guardian_id: i64,
    relation: &str,
    is_primary: bool,
) -> anyhow::Result<bool> {
    let before = primary_flag(conn, santri_id, guardian_id).await?;
    let linked = attach_in(conn, santri_id, guardian_id, relation, is_primary).await?;
    if before == Some(false) && is_primary {
        let detail = json!({ "santri_id": santri_id });
        audit::log(
            &mut *conn,
            Some(actor),
            "set_primary",
            ENTITY,
            Some(guardian_id),
            detail,
        )
        .await?;
    }
    if linked {
        // The first guardian is primary even if that was not asked for.
        let is_primary = primary_flag(conn, santri_id, guardian_id).await? == Some(true);
        let detail = json!({
            "santri_id": santri_id,
            "relation": relation,
            "is_primary": is_primary,
        });
        audit::log(
            conn,
            Some(actor),
            "attach",
            ENTITY,
            Some(guardian_id),
            detail,
        )
        .await?;
    }
    Ok(linked)
}

/// Changes a guardian. `wa_number` must be normalized already. The opt-in
/// belongs to the number, so a new number starts without one.
pub async fn update(
    pool: &SqlitePool,
    actor: i64,
    id: i64,
    full_name: &str,
    wa_number: Option<&str>,
) -> Result<(), ChangeError> {
    let consent = Consent::Unchanged;
    update_with_consent(pool, actor, id, full_name, wa_number, None, consent).await
}

/// The `wa_status`, `opt_in_method` and `opt_in_at` of a guardian.
type OptIn = (String, Option<String>, Option<String>);

/// The opt-in after a save. `stored` is what it was, `changed` whether the
/// number is another one now.
fn opt_in_after(
    stored: OptIn,
    changed: bool,
    has_number: bool,
    consent: Consent,
) -> Result<OptIn, ChangeError> {
    let was_stopped = stored.0 == "berhenti";
    let stored_method = stored.1.clone();
    let current: OptIn = if changed {
        ("belum".to_owned(), None, None)
    } else {
        stored
    };
    match consent {
        Consent::Unchanged | Consent::Kept { ticked: false } => Ok(current),
        Consent::Kept { ticked: true } if !has_number => Err(ChangeError::NumberNeeded),
        Consent::Kept { ticked: true } if changed => Err(ChangeError::NumberChanged),
        Consent::Kept { ticked: true } => Ok(current),
        Consent::Withdrawn if current.0 == "terdaftar" => Ok(("belum".to_owned(), None, None)),
        Consent::Withdrawn => Ok(current),
        Consent::Given(method) => {
            let method = method.trim();
            if !has_number {
                return Err(ChangeError::NumberNeeded);
            }
            if method.is_empty() {
                return Err(ChangeError::MethodNeeded);
            }
            if method.chars().count() > MAX_METHOD_CHARS {
                return Err(ChangeError::MethodTooLong);
            }
            // The form carries the stored method, which is no new consent.
            let anew = stored_method.as_deref() != Some(method);
            // Nor does it cover another number.
            if !anew && changed {
                return Err(ChangeError::NumberChanged);
            }
            if !anew && was_stopped {
                return Err(ChangeError::NewMethodNeeded);
            }
            // An opt-in that stays as it was keeps its time.
            if !anew && current.0 == "terdaftar" {
                return Ok(current);
            }
            let now = db::timestamp(OffsetDateTime::now_utc())?;
            Ok(("terdaftar".to_owned(), Some(method.to_owned()), Some(now)))
        }
    }
}

/// [`update`], with the consent as the edit form gives it. `shown_number` is the
/// number the form was opened with, empty for none: if another one is stored by
/// now, nothing is saved.
pub async fn update_with_consent(
    pool: &SqlitePool,
    actor: i64,
    id: i64,
    full_name: &str,
    wa_number: Option<&str>,
    shown_number: Option<&str>,
    consent: Consent<'_>,
) -> Result<(), ChangeError> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let (old_number, status, method, at): (Option<String>, String, Option<String>, Option<String>) =
        sqlx::query_as(
            "SELECT wa_number, wa_status, opt_in_method, opt_in_at FROM guardians WHERE id = ?",
        )
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(ChangeError::NotFound)?;
    if shown_number.is_some_and(|shown| shown != old_number.as_deref().unwrap_or_default()) {
        return Err(ChangeError::Stale);
    }
    let changed = old_number.as_deref() != wa_number;
    let before = status.clone();
    let (status, method, at) =
        opt_in_after((status, method, at), changed, wa_number.is_some(), consent)?;
    sqlx::query(
        "UPDATE guardians SET full_name = ?, wa_number = ?, wa_status = ?, opt_in_method = ?, \
         opt_in_at = ? WHERE id = ?",
    )
    .bind(full_name)
    .bind(wa_number)
    .bind(&status)
    .bind(&method)
    .bind(at)
    .bind(id)
    .execute(&mut *tx)
    .await?;
    let withdrawn = before == "terdaftar" && status != "terdaftar";
    if let Some(old) = old_number.as_deref().filter(|_| changed || withdrawn) {
        let why = if changed {
            NoReplies::NumberReplaced
        } else {
            NoReplies::NotRegistered
        };
        outbox::fail_replies_to_in(&mut tx, old, why).await?;
    }
    let mut detail = json!({ "full_name": full_name, "wa_number": wa_number });
    if before != status {
        detail["wa_status"] = json!(status);
        detail["opt_in_method"] = json!(method);
    }
    audit::log(&mut *tx, Some(actor), "update", ENTITY, Some(id), detail).await?;
    tx.commit().await?;
    Ok(())
}

/// Makes a guardian of the santri their primary contact.
pub async fn set_primary(
    pool: &SqlitePool,
    actor: i64,
    santri_id: i64,
    guardian_id: i64,
) -> Result<(), ChangeError> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let is_primary = primary_flag(&mut tx, santri_id, guardian_id)
        .await?
        .ok_or(ChangeError::NotFound)?;
    if !is_primary {
        mark_primary(&mut tx, santri_id, guardian_id).await?;
        let detail = json!({ "santri_id": santri_id });
        audit::log(
            &mut *tx,
            Some(actor),
            "set_primary",
            ENTITY,
            Some(guardian_id),
            detail,
        )
        .await?;
        tx.commit().await?;
    }
    Ok(())
}

/// Unlinks a guardian from a santri; the guardian is kept. If they were the
/// primary contact, the guardian linked the longest takes over.
pub async fn detach(
    pool: &SqlitePool,
    actor: i64,
    santri_id: i64,
    guardian_id: i64,
) -> Result<(), ChangeError> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let was_primary: bool = sqlx::query_scalar(
        "DELETE FROM santri_guardians WHERE santri_id = ? AND guardian_id = ? \
         RETURNING is_primary",
    )
    .bind(santri_id)
    .bind(guardian_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(ChangeError::NotFound)?;
    let detail = json!({ "santri_id": santri_id });
    audit::log(
        &mut *tx,
        Some(actor),
        "detach",
        ENTITY,
        Some(guardian_id),
        detail,
    )
    .await?;
    if was_primary {
        let next: Option<i64> = sqlx::query_scalar(
            "SELECT guardian_id FROM santri_guardians WHERE santri_id = ? ORDER BY rowid LIMIT 1",
        )
        .bind(santri_id)
        .fetch_optional(&mut *tx)
        .await?;
        if let Some(next) = next {
            mark_primary(&mut tx, santri_id, next).await?;
            let detail = json!({ "santri_id": santri_id });
            audit::log(
                &mut *tx,
                Some(actor),
                "set_primary",
                ENTITY,
                Some(next),
                detail,
            )
            .await?;
        }
    }
    tx.commit().await?;
    Ok(())
}
