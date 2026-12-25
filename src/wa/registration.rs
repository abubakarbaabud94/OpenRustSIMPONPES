//! Who may receive the pondok's messages: `DAFTAR <NIS>` asks for it, which an
//! admin has to approve, and `BERHENTI` ends it.
//!
//! What handles a message runs inside the transaction of that message.

use serde_json::json;
use sqlx::{SqliteConnection, SqlitePool};
use time::OffsetDateTime;

use super::outbox::{self, MsgKind, NewMessage, NoReplies};
use super::settings::{self, Mode};
use crate::santri::{self, Santri};
use crate::{audit, db, wali};

const ENTITY: &str = "wa_registration";

/// What a registered guardian can send.
pub const COMMANDS: &str = "SPP atau TAGIHAN - tagihan yang belum lunas\n\
     HAFALAN - rekap hafalan 4 minggu terakhir\n\
     Kirim foto bukti transfer - untuk diperiksa bendahara\n\
     BERHENTI - berhenti menerima pesan dari pondok";

const NO_NIS: &str = "Kirim DAFTAR <NIS>, contoh: DAFTAR 12345";
pub(super) const STOPPED: &str = "Anda tidak akan lagi menerima pesan dari pondok. \
     Kirim DAFTAR <NIS> untuk mendaftar lagi.";
/// The most characters of an unknown NIS that are sent back.
const ECHOED_NIS_CHARS: usize = 30;

/// The message to a guardian who has just been approved. The commands only work
/// in API mode; a request from then can be approved later.
pub fn welcome(mode: Mode) -> String {
    match mode {
        Mode::Api => format!("Pendaftaran disetujui. Perintah yang bisa dipakai:\n{COMMANDS}"),
        Mode::Manual => {
            "Pendaftaran disetujui. Pesan dari pondok akan dikirim ke nomor ini.".to_owned()
        }
    }
}

/// The santri with exactly this NIS.
pub(super) async fn santri_in(
    conn: &mut SqliteConnection,
    nis: &str,
) -> anyhow::Result<Option<i64>> {
    Ok(sqlx::query_scalar("SELECT id FROM santri WHERE nis = ?")
        .bind(nis)
        .fetch_optional(conn)
        .await?)
}

/// Handles `DAFTAR <NIS>` from `number` and returns the reply. `guardian_id` is
/// the registered guardian with that number, if any: for their own child there
/// is nothing left to approve.
pub(super) async fn request_in(
    conn: &mut SqliteConnection,
    number: &str,
    guardian_id: Option<i64>,
    nis: &str,
    now: OffsetDateTime,
) -> anyhow::Result<String> {
    if nis.is_empty() {
        return Ok(NO_NIS.to_owned());
    }
    let santri_id = santri_in(conn, nis).await?;
    let Some(santri_id) = santri_id else {
        let nis: String = nis.chars().take(ECHOED_NIS_CHARS).collect();
        return Ok(format!(
            "NIS {nis} tidak ditemukan. Periksa lagi NIS santri."
        ));
    };
    let linked: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM santri_guardians WHERE santri_id = ? AND guardian_id = ?)",
    )
    .bind(santri_id)
    .bind(guardian_id)
    .fetch_one(&mut *conn)
    .await?;
    if linked {
        return Ok(welcome(settings::mode_in(conn).await?));
    }
    // The open request of this number and NIS is kept, if there is one.
    sqlx::query(
        "INSERT INTO wa_registrations(from_number, nis, santri_id, created_at) \
         VALUES (?, ?, ?, ?) ON CONFLICT DO NOTHING",
    )
    .bind(number)
    .bind(nis)
    .bind(santri_id)
    .bind(db::timestamp(now)?)
    .execute(conn)
    .await?;
    Ok(format!(
        "Permintaan pendaftaran untuk NIS {nis} sudah kami terima. Admin pondok akan memeriksanya."
    ))
}

/// Handles `BERHENTI` from a registered guardian and returns the reply. The
/// waiting requests of their number are refused with it.
pub(super) async fn stop_in(
    conn: &mut SqliteConnection,
    guardian_id: i64,
    number: &str,
    now: OffsetDateTime,
) -> anyhow::Result<String> {
    close_waiting_in(conn, number, now).await?;
    sqlx::query("UPDATE guardians SET wa_status = 'berhenti' WHERE id = ?")
        .bind(guardian_id)
        .execute(&mut *conn)
        .await?;
    let detail = json!({ "wa_status": "berhenti" });
    audit::log(conn, None, "stop", "guardian", Some(guardian_id), detail).await?;
    Ok(STOPPED.to_owned())
}

/// Refuses the waiting requests of a number, and says how many there were.
async fn close_waiting_in(
    conn: &mut SqliteConnection,
    number: &str,
    now: OffsetDateTime,
) -> anyhow::Result<u64> {
    let result = sqlx::query(
        "UPDATE wa_registrations SET status = 'ditolak', decided_at = ? \
         WHERE from_number = ? AND status = 'menunggu'",
    )
    .bind(db::timestamp(now)?)
    .bind(number)
    .execute(conn)
    .await?;
    Ok(result.rows_affected())
}

/// Handles `BERHENTI` from a number that is not connected. Returns whether it
/// had requests waiting, which are now refused.
pub(super) async fn withdraw_in(
    conn: &mut SqliteConnection,
    number: &str,
    now: OffsetDateTime,
) -> anyhow::Result<bool> {
    let closed = close_waiting_in(conn, number, now).await?;
    if closed > 0 {
        let detail = json!({ "closed": closed });
        audit::log(conn, None, "stop", ENTITY, None, detail).await?;
    }
    Ok(closed > 0)
}

/// A guardian already recorded for the santri of a request.
#[derive(Debug, Clone)]
pub struct Contact {
    pub guardian: wali::Linked,
    /// Whether the request came from their number.
    pub cocok: bool,
    /// Their other santri, as `Budi (002), Citra (003)`; empty if none.
    pub others: String,
}

/// The guardian who has the number of a request.
#[derive(Debug, Clone)]
pub struct Owner {
    pub id: i64,
    pub full_name: String,
    pub wa_status: String,
    /// Their santri other than that of the request, like [`Contact::others`].
    pub others: String,
}

impl Owner {
    pub fn wa_status_label(&self) -> &str {
        wali::wa_status_label(&self.wa_status)
    }
}

/// A request waiting for an admin, and what is known about it.
#[derive(Debug, Clone)]
pub struct PendingRow {
    pub id: i64,
    pub from_number: String,
    pub nis: String,
    /// RFC 3339 UTC.
    pub created_at: String,
    /// `None` if the santri has been deleted.
    pub santri: Option<Santri>,
    pub guardians: Vec<Contact>,
    pub owner: Option<Owner>,
    /// Whether the number is that of a guardian of the santri.
    pub cocok: bool,
}

impl PendingRow {
    /// The owner of the number, if not yet a guardian of the santri.
    pub fn outside_owner(&self) -> Option<&Owner> {
        self.owner.as_ref().filter(|_| !self.cocok)
    }
}

/// The waiting requests, the oldest first.
pub async fn pending(pool: &SqlitePool) -> anyhow::Result<Vec<PendingRow>> {
    let waiting: Vec<(i64, String, String, Option<i64>, String)> = sqlx::query_as(
        "SELECT id, from_number, nis, santri_id, created_at FROM wa_registrations \
         WHERE status = 'menunggu' ORDER BY id",
    )
    .fetch_all(pool)
    .await?;
    let mut rows = Vec::with_capacity(waiting.len());
    for (id, from_number, nis, santri_id, created_at) in waiting {
        let (santri, linked) = match santri_id {
            Some(santri_id) => (
                santri::find(pool, santri_id).await?,
                wali::list_for(pool, santri_id).await?,
            ),
            None => (None, Vec::new()),
        };
        let guardians: Vec<Contact> = linked
            .into_iter()
            .map(|guardian| Contact {
                cocok: guardian.wa_number.as_deref() == Some(from_number.as_str()),
                guardian,
                others: String::new(),
            })
            .collect();
        let owner = wali::find_by_wa(pool, &from_number)
            .await?
            .map(|owner| Owner {
                id: owner.id,
                full_name: owner.full_name,
                wa_status: owner.wa_status,
                others: String::new(),
            });
        rows.push(PendingRow {
            id,
            cocok: guardians.iter().any(|contact| contact.cocok),
            from_number,
            nis,
            created_at,
            santri,
            guardians,
            owner,
        });
    }
    add_others(pool, &mut rows).await?;
    Ok(rows)
}

/// Fills in the other santri of every guardian shown, with one query.
async fn add_others(pool: &SqlitePool, rows: &mut [PendingRow]) -> anyhow::Result<()> {
    let ids: Vec<i64> = rows
        .iter()
        .flat_map(|row| {
            let linked = row.guardians.iter().map(|contact| contact.guardian.id);
            linked.chain(row.owner.as_ref().map(|owner| owner.id))
        })
        .collect();
    let links: Vec<(i64, i64, String, String)> = sqlx::query_as(
        "SELECT sg.guardian_id, s.id, s.full_name, s.nis \
         FROM santri_guardians sg JOIN santri s ON s.id = sg.santri_id \
         WHERE sg.guardian_id IN (SELECT value FROM json_each(?)) \
         ORDER BY s.full_name COLLATE NOCASE, s.id",
    )
    .bind(serde_json::to_string(&ids)?)
    .fetch_all(pool)
    .await?;
    for row in rows {
        let santri_id = row.santri.as_ref().map(|santri| santri.id);
        let others = |guardian_id: i64| {
            links
                .iter()
                .filter(|(of, santri, ..)| *of == guardian_id && Some(*santri) != santri_id)
                .map(|(.., name, nis)| format!("{name} ({nis})"))
                .collect::<Vec<_>>()
                .join(", ")
        };
        for contact in &mut row.guardians {
            contact.others = others(contact.guardian.id);
        }
        if let Some(owner) = &mut row.owner {
            owner.others = others(owner.id);
        }
    }
    Ok(())
}

/// How many requests are waiting.
pub async fn pending_count(pool: &SqlitePool) -> anyhow::Result<i64> {
    Ok(
        sqlx::query_scalar("SELECT COUNT(*) FROM wa_registrations WHERE status = 'menunggu'")
            .fetch_one(pool)
            .await?,
    )
}

/// Who the sender of an approved request is.
#[derive(Debug, Clone)]
pub enum ApproveChoice {
    /// A guardian of the santri, or the one who already has the number, who is
    /// then linked to the santri too.
    Existing {
        guardian_id: i64,
        /// Their number as the admin saw it; `None` if they had none.
        shown_number: Option<String>,
        /// Needed only for a new link.
        relation: Option<String>,
        primary: bool,
    },
    New {
        full_name: String,
        relation: String,
        primary: bool,
    },
}

/// Why a request was not decided.
#[derive(Debug)]
pub enum RegError {
    NotFound,
    /// Approved or refused already.
    Decided,
    NoSantri,
    /// Neither a guardian of the santri nor the owner of the number.
    UnknownGuardian,
    /// The guardian's number is no longer the one the admin saw.
    GuardianChanged,
    /// The name of the guardian who has the number.
    NumberTaken(String),
    NameRequired,
    RelationRequired,
    Internal(anyhow::Error),
}

impl RegError {
    /// The message for the page, if there is one.
    pub fn message(&self) -> Option<String> {
        let text = match self {
            RegError::NotFound | RegError::Internal(_) => return None,
            RegError::Decided => "Permintaan ini sudah diproses",
            RegError::NoSantri => "Santri untuk permintaan ini sudah tidak ada",
            RegError::UnknownGuardian => "Wali ini tidak terhubung dengan santri ini",
            RegError::GuardianChanged => {
                "Data wali sudah berubah. Periksa lagi sebelum menyetujui."
            }
            RegError::NumberTaken(name) => {
                return Some(format!("Nomor ini sudah dipakai wali {name}"));
            }
            RegError::NameRequired => "Nama wajib diisi",
            RegError::RelationRequired => "Hubungan wajib dipilih",
        };
        Some(text.to_owned())
    }
}

impl From<sqlx::Error> for RegError {
    fn from(error: sqlx::Error) -> Self {
        RegError::Internal(error.into())
    }
}

impl From<anyhow::Error> for RegError {
    fn from(error: anyhow::Error) -> Self {
        RegError::Internal(error)
    }
}

/// The number and santri of a request that is still waiting.
async fn waiting_in(
    conn: &mut SqliteConnection,
    id: i64,
) -> Result<(String, Option<i64>), RegError> {
    let (number, santri_id, status): (String, Option<i64>, String) =
        sqlx::query_as("SELECT from_number, santri_id, status FROM wa_registrations WHERE id = ?")
            .bind(id)
            .fetch_optional(conn)
            .await?
            .ok_or(RegError::NotFound)?;
    if status != "menunggu" {
        return Err(RegError::Decided);
    }
    Ok((number, santri_id))
}

async fn decide_in(
    conn: &mut SqliteConnection,
    actor: i64,
    id: i64,
    status: &str,
    now: &str,
) -> anyhow::Result<()> {
    sqlx::query(
        "UPDATE wa_registrations SET status = ?, decided_by = ?, decided_at = ? WHERE id = ?",
    )
    .bind(status)
    .bind(actor)
    .bind(now)
    .bind(id)
    .execute(conn)
    .await?;
    Ok(())
}

/// The relation to use for a link: the stored one if there is a link already.
async fn link_of(
    conn: &mut SqliteConnection,
    santri_id: i64,
    guardian_id: i64,
) -> anyhow::Result<Option<String>> {
    Ok(sqlx::query_scalar(
        "SELECT relation FROM santri_guardians WHERE santri_id = ? AND guardian_id = ?",
    )
    .bind(santri_id)
    .bind(guardian_id)
    .fetch_optional(conn)
    .await?)
}

fn known(relation: &str) -> Result<&str, RegError> {
    wali::RELATIONS
        .contains(&relation)
        .then_some(relation)
        .ok_or(RegError::RelationRequired)
}

/// Connects the sender of a request to its santri, registers them and queues
/// the welcome.
pub async fn approve(
    pool: &SqlitePool,
    actor: i64,
    id: i64,
    choice: ApproveChoice,
) -> Result<(), RegError> {
    let now = db::timestamp(OffsetDateTime::now_utc())?;
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let (number, santri_id) = waiting_in(&mut tx, id).await?;
    let santri_id = santri_id.ok_or(RegError::NoSantri)?;
    let owner = wali::find_by_wa_in(&mut tx, &number).await?;

    let mut old_number: Option<String> = None;
    let guardian_id = match choice {
        ApproveChoice::Existing {
            guardian_id,
            shown_number,
            relation,
            primary,
        } => {
            let stored: Option<String> =
                sqlx::query_scalar("SELECT wa_number FROM guardians WHERE id = ?")
                    .bind(guardian_id)
                    .fetch_optional(&mut *tx)
                    .await?
                    .ok_or(RegError::UnknownGuardian)?;
            if stored != shown_number {
                return Err(RegError::GuardianChanged);
            }
            let linked = link_of(&mut tx, santri_id, guardian_id).await?;
            let owns = owner.as_ref().is_some_and(|o| o.id == guardian_id);
            if linked.is_none() && !owns {
                return Err(RegError::UnknownGuardian);
            }
            if let Some(owner) = owner.filter(|o| o.id != guardian_id) {
                return Err(RegError::NumberTaken(owner.full_name));
            }
            let new_link = linked.is_none();
            if new_link || primary {
                let relation = match &linked {
                    Some(stored) => stored.as_str(),
                    None => known(relation.as_deref().unwrap_or_default())?,
                };
                wali::link_in(&mut tx, actor, santri_id, guardian_id, relation, primary).await?;
            }
            old_number = stored;
            guardian_id
        }
        ApproveChoice::New {
            full_name,
            relation,
            primary,
        } => {
            if let Some(owner) = owner {
                return Err(RegError::NumberTaken(owner.full_name));
            }
            let full_name = full_name.trim();
            if full_name.is_empty() {
                return Err(RegError::NameRequired);
            }
            let relation = known(&relation)?;
            let guardian_id = wali::create_in(&mut tx, full_name, Some(&number)).await?;
            let detail = json!({ "full_name": full_name, "wa_number": number });
            let actor_id = Some(actor);
            audit::log(
                &mut *tx,
                actor_id,
                "create",
                "guardian",
                Some(guardian_id),
                detail,
            )
            .await?;
            wali::link_in(&mut tx, actor, santri_id, guardian_id, relation, primary).await?;
            guardian_id
        }
    };
    sqlx::query(
        "UPDATE guardians SET wa_number = ?, wa_status = 'terdaftar', opt_in_method = ?, \
         opt_in_at = ? WHERE id = ?",
    )
    .bind(&number)
    .bind(wali::METHOD_DAFTAR)
    .bind(&now)
    .bind(guardian_id)
    .execute(&mut *tx)
    .await?;
    decide_in(&mut tx, actor, id, "disetujui", &now).await?;
    let mut detail = json!({
        "guardian_id": guardian_id,
        "santri_id": santri_id,
        "wa_number": number,
    });
    if let Some(old) = old_number.filter(|old| *old != number) {
        outbox::fail_replies_to_in(&mut tx, &old, NoReplies::NumberReplaced).await?;
        detail["old_wa_number"] = json!(old);
    }
    audit::log(&mut *tx, Some(actor), "approve", ENTITY, Some(id), detail).await?;
    let welcome = NewMessage {
        kind: MsgKind::Balasan,
        guardian_id: Some(guardian_id),
        to_number: number,
        body: welcome(settings::mode_in(&mut tx).await?),
        ..NewMessage::default()
    };
    outbox::enqueue_in(&mut tx, welcome).await?;
    tx.commit().await?;
    Ok(())
}

/// Refuses a request. Nothing is sent.
pub async fn reject(pool: &SqlitePool, actor: i64, id: i64) -> Result<(), RegError> {
    let now = db::timestamp(OffsetDateTime::now_utc())?;
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let (number, _) = waiting_in(&mut tx, id).await?;
    decide_in(&mut tx, actor, id, "ditolak", &now).await?;
    let detail = json!({ "wa_number": number });
    audit::log(&mut *tx, Some(actor), "reject", ENTITY, Some(id), detail).await?;
    tx.commit().await?;
    Ok(())
}
