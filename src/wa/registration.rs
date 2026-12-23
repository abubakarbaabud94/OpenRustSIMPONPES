//! Who may receive the pondok's messages: `DAFTAR <NIS>` asks for it, which an
//! admin has to approve, and `BERHENTI` ends it.
//!
//! Everything here runs inside the transaction of the incoming message.

use serde_json::json;
use sqlx::SqliteConnection;
use time::OffsetDateTime;

use crate::{audit, db};

/// What a registered guardian can send.
pub const COMMANDS: &str = "SPP atau TAGIHAN - tagihan yang belum lunas\n\
     HAFALAN - rekap hafalan 4 minggu terakhir\n\
     Kirim foto bukti transfer - untuk diperiksa bendahara\n\
     BERHENTI - berhenti menerima pesan dari pondok";

const NO_NIS: &str = "Kirim DAFTAR <NIS>, contoh: DAFTAR 12345";
const STOPPED: &str = "Anda tidak akan lagi menerima pesan dari pondok. \
     Kirim DAFTAR <NIS> untuk mendaftar lagi.";
/// The most characters of an unknown NIS that are sent back.
const ECHOED_NIS_CHARS: usize = 30;

/// The message to a guardian who has just been approved.
pub fn welcome() -> String {
    format!("Pendaftaran disetujui. Perintah yang bisa dipakai:\n{COMMANDS}")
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
        return Ok(welcome());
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
    sqlx::query(
        "UPDATE wa_registrations SET status = 'ditolak', decided_at = ? \
         WHERE from_number = ? AND status = 'menunggu'",
    )
    .bind(db::timestamp(now)?)
    .bind(number)
    .execute(&mut *conn)
    .await?;
    sqlx::query("UPDATE guardians SET wa_status = 'berhenti' WHERE id = ?")
        .bind(guardian_id)
        .execute(&mut *conn)
        .await?;
    let detail = json!({ "wa_status": "berhenti" });
    audit::log(conn, None, "stop", "guardian", Some(guardian_id), detail).await?;
    Ok(STOPPED.to_owned())
}
