//! The messages that events in finance cause.
//!
//! The `*_in` functions run inside the transaction of the event, and read
//! everything through its connection: a second connection from the pool could
//! exhaust it while the write lock is held. Missing WhatsApp data (no
//! guardian, text or account) never makes the event fail; there is then no
//! message, or a built-in wording.

use serde_json::json;
use sqlx::{SqliteConnection, SqlitePool};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use super::outbox::{self, MsgKind, NewMessage, Recipient};
use super::template::{self, Kind};
use crate::audit;
use crate::error::AppError;
use crate::finance::bills::{self, Bill};
use crate::finance::{clock, date_label, money, settings};

const NO_ACCOUNT: &str = "rekening pondok (hubungi bendahara)";

/// The longest list of bills in a message, in characters.
const MAX_LIST_CHARS: usize = 600;

/// The lines of `{daftar}`, joined. When they do not all fit, as many as do and
/// how many are left out.
fn join_bills(lines: &[String]) -> String {
    let all = lines.join("; ");
    if all.chars().count() <= MAX_LIST_CHARS {
        return all;
    }
    let cut = |shown: usize| {
        format!(
            "{}; dan {} tagihan lain",
            lines[..shown].join("; "),
            lines.len() - shown
        )
    };
    // A line is far shorter than the limit, so one always fits.
    let shown = (2..lines.len())
        .rev()
        .find(|&shown| cut(shown).chars().count() <= MAX_LIST_CHARS)
        .unwrap_or(1);
    cut(shown)
}

/// Queues a message written from a template; `values` are in the order of the
/// placeholders of `kind`.
async fn queue(
    conn: &mut SqliteConnection,
    kind: Kind,
    text: &str,
    to: Recipient,
    values: Vec<String>,
    dedupe_key: Option<String>,
    bill_ids: Option<Vec<i64>>,
) -> anyhow::Result<Option<i64>> {
    let named: Vec<(&str, String)> = kind
        .placeholders()
        .iter()
        .copied()
        .zip(values.iter().cloned())
        .collect();
    let new = NewMessage {
        kind: match kind {
            Kind::Tagihan => MsgKind::Tagihan,
            Kind::Konfirmasi => MsgKind::Konfirmasi,
            Kind::Ditolak => MsgKind::Ditolak,
            Kind::Hafalan => MsgKind::Hafalan,
        },
        guardian_id: Some(to.guardian_id),
        to_number: to.wa_number,
        body: template::render(text, &named),
        params: Some(values.iter().map(|value| template::param(value)).collect()),
        dedupe_key,
        bill_ids,
    };
    outbox::enqueue_in(conn, new).await
}

/// What the message about new bills says once for every santri.
struct BillText {
    text: String,
    account: String,
}

impl BillText {
    async fn read(conn: &mut SqliteConnection) -> anyhow::Result<Self> {
        let account = settings::first_active_account_in(conn).await?.map_or_else(
            || NO_ACCOUNT.to_owned(),
            |a| {
                format!(
                    "{} {} a.n. {}",
                    a.bank_name, a.account_number, a.account_holder
                )
            },
        );
        Ok(Self {
            text: template::text_in(conn, Kind::Tagihan).await?,
            account,
        })
    }

    /// One message about `bills`, all of the same santri and at least one.
    async fn queue(
        &self,
        conn: &mut SqliteConnection,
        to: Recipient,
        bills: &[Bill],
        dedupe_key: Option<String>,
    ) -> anyhow::Result<Option<i64>> {
        let lines: Vec<String> = bills
            .iter()
            .map(|bill| {
                format!(
                    "{} {} (kode {})",
                    bill.title,
                    money::format_rupiah(bill.transfer_amount()),
                    bill.code_label()
                )
            })
            .collect();
        let values = vec![
            to.name.clone(),
            bills[0].santri_name.clone(),
            join_bills(&lines),
            self.account.clone(),
        ];
        let ids = bills.iter().map(|bill| bill.id).collect();
        queue(
            conn,
            Kind::Tagihan,
            &self.text,
            to,
            values,
            dedupe_key,
            Some(ids),
        )
        .await
    }
}

/// Tells each santri's primary contact about the bills just made: one message
/// per santri. Returns how many messages were queued.
pub async fn bills_created_in(
    conn: &mut SqliteConnection,
    bill_ids: &[i64],
) -> anyhow::Result<u32> {
    if bill_ids.is_empty() {
        return Ok(0);
    }
    let bills = bills::by_ids_in(conn, bill_ids).await?;
    let text = BillText::read(conn).await?;
    let mut queued = 0;
    for group in bills.chunk_by(|a, b| a.santri_id == b.santri_id) {
        let santri_id = group[0].santri_id;
        let Some(to) = outbox::recipient_for_santri_in(conn, santri_id).await? else {
            continue;
        };
        // The group is in id order, so the first is the smallest.
        let key = format!("tagihan:{santri_id}:{}", group[0].id);
        if text.queue(conn, to, group, Some(key)).await?.is_some() {
            queued += 1;
        }
    }
    Ok(queued)
}

/// Thanks the santri's primary contact for a payment.
pub async fn payment_recorded_in(
    conn: &mut SqliteConnection,
    payment_id: i64,
) -> anyhow::Result<()> {
    let (santri_id, santri, bill, amount, paid_on, receipt): (
        i64,
        String,
        String,
        i64,
        String,
        String,
    ) = sqlx::query_as(
        "SELECT b.santri_id, s.full_name, b.title, p.amount + p.rounding_amount, p.paid_on, \
         p.receipt_no FROM payments p JOIN bills b ON b.id = p.bill_id \
         JOIN santri s ON s.id = b.santri_id WHERE p.id = ?",
    )
    .bind(payment_id)
    .fetch_one(&mut *conn)
    .await?;
    let Some(to) = outbox::recipient_for_santri_in(conn, santri_id).await? else {
        return Ok(());
    };
    let text = template::text_in(conn, Kind::Konfirmasi).await?;
    let values = vec![
        to.name.clone(),
        bill,
        santri,
        money::format_rupiah(amount),
        date_label(&paid_on),
        receipt,
    ];
    let key = format!("konfirmasi:{payment_id}");
    queue(conn, Kind::Konfirmasi, &text, to, values, Some(key), None).await?;
    Ok(())
}

/// Tells that a proof was rejected: to the guardian who sent it over WhatsApp,
/// otherwise to the santri's primary contact.
pub async fn proof_rejected_in(conn: &mut SqliteConnection, proof_id: i64) -> anyhow::Result<()> {
    let (source, guardian_id, santri_id, created_at, reason): (
        String,
        Option<i64>,
        Option<i64>,
        String,
        String,
    ) = sqlx::query_as(
        "SELECT source, guardian_id, santri_id, created_at, COALESCE(reject_reason, '') \
         FROM transfer_proofs WHERE id = ?",
    )
    .bind(proof_id)
    .fetch_one(&mut *conn)
    .await?;
    let to = if source == "wa" {
        sqlx::query_as(
            "SELECT id AS guardian_id, full_name AS name, wa_number FROM guardians \
             WHERE id = ? AND wa_status = 'terdaftar' AND wa_number <> ''",
        )
        .bind(guardian_id)
        .fetch_optional(&mut *conn)
        .await?
    } else if let Some(santri_id) = santri_id {
        outbox::recipient_for_santri_in(conn, santri_id).await?
    } else {
        None
    };
    let Some(to): Option<Recipient> = to else {
        return Ok(());
    };
    let text = template::text_in(conn, Kind::Ditolak).await?;
    let zone = settings::zone_in(conn).await?;
    let sent_on = clock::local_date_of(OffsetDateTime::parse(&created_at, &Rfc3339)?, zone);
    let values = vec![to.name.clone(), date_label(&sent_on.to_string()), reason];
    let key = format!("ditolak:{proof_id}");
    queue(conn, Kind::Ditolak, &text, to, values, Some(key), None).await?;
    Ok(())
}

/// What became of a reminder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reminder {
    Queued,
    NothingToPay,
    /// The primary contact is missing or not registered.
    NoRecipient,
}

/// Queues a reminder of everything a santri still has to pay, as often as
/// asked.
pub async fn bills_reminder(
    pool: &SqlitePool,
    actor: i64,
    santri_id: i64,
) -> Result<Reminder, AppError> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let open = bills::open_for_santri_in(&mut tx, santri_id).await?;
    if open.is_empty() {
        return Ok(Reminder::NothingToPay);
    }
    let Some(to) = outbox::recipient_for_santri_in(&mut tx, santri_id).await? else {
        return Ok(Reminder::NoRecipient);
    };
    let text = BillText::read(&mut tx).await?;
    // Without a dedupe key it is always queued.
    let id = text.queue(&mut tx, to, &open, None).await?;
    let detail = json!({ "santri_id": santri_id, "kind": "tagihan" });
    audit::log(&mut *tx, Some(actor), "create", "wa_outbox", id, detail).await?;
    tx.commit().await?;
    Ok(Reminder::Queued)
}
