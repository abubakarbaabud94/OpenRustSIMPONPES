//! The messages that events in finance cause, and the scheduled recap of
//! hafalan.
//!
//! The `*_in` functions run inside the transaction of the event, and read
//! everything through its connection: a second connection from the pool could
//! exhaust it while the write lock is held. Missing WhatsApp data (no
//! guardian, text or account) never makes the event fail; there is then no
//! message, or a built-in wording.

use std::collections::HashMap;

use serde_json::json;
use sqlx::{SqliteConnection, SqlitePool};
use time::format_description::well_known::Rfc3339;
use time::{Date, Duration, OffsetDateTime};

use super::outbox::{self, MsgKind, NewMessage, Recipient};
use super::settings::{self as wa_settings, RekapFrequency};
use super::template::{self, Kind};
use crate::audit;
use crate::error::AppError;
use crate::finance::bills::{self, Bill};
use crate::finance::{billing, clock, date_label, money, settings};
use crate::hafalan::rekap;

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
/// placeholders of `kind`. `about` holds its key and what it is about; the rest
/// is filled in here.
async fn queue(
    conn: &mut SqliteConnection,
    kind: Kind,
    text: &str,
    to: Recipient,
    values: Vec<String>,
    about: NewMessage,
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
        ..about
    };
    outbox::enqueue_in(conn, new).await
}

/// The account to transfer to, as messages name it, in the form of a template
/// parameter: the text and the parameters of a message then hold the same.
pub(super) async fn account_in(conn: &mut SqliteConnection) -> anyhow::Result<String> {
    Ok(settings::first_active_account_in(conn).await?.map_or_else(
        || NO_ACCOUNT.to_owned(),
        |a| {
            template::param(&format!(
                "{} {} a.n. {}",
                a.bank_name, a.account_number, a.account_holder
            ))
        },
    ))
}

/// Makes the unsent bill messages name the account of now. Called after every
/// change of a bank account, in its transaction.
pub async fn account_changed_in(conn: &mut SqliteConnection) -> anyhow::Result<()> {
    let account = account_in(conn).await?;
    outbox::rename_account_in(conn, &account).await
}

/// What the message about new bills says once for every santri.
struct BillText {
    text: String,
    account: String,
}

impl BillText {
    async fn read(conn: &mut SqliteConnection) -> anyhow::Result<Self> {
        Ok(Self {
            text: template::text_in(conn, Kind::Tagihan).await?,
            account: account_in(conn).await?,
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
            NewMessage {
                dedupe_key,
                bill_ids: Some(ids),
                santri_id: Some(bills[0].santri_id),
                ..NewMessage::default()
            },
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
    let about = NewMessage {
        dedupe_key: Some(format!("konfirmasi:{payment_id}")),
        santri_id: Some(santri_id),
        payment_id: Some(payment_id),
        ..NewMessage::default()
    };
    queue(conn, Kind::Konfirmasi, &text, to, values, about).await?;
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
    let about = NewMessage {
        dedupe_key: Some(format!("ditolak:{proof_id}")),
        santri_id,
        proof_id: Some(proof_id),
        ..NewMessage::default()
    };
    queue(conn, Kind::Ditolak, &text, to, values, about).await?;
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

/// A recap is still made this many days after its day, if the program did not
/// run then or the recap was switched on late.
const CATCH_UP_DAYS: u8 = 6;

/// The week or month that a recap is about, both ends included.
struct Period {
    from: Date,
    to: Date,
    /// `{periode}` in the message.
    label: String,
    /// The setting that holds `from` of the latest period of this kind that was
    /// done: each kind has its own, so that changing the frequency neither skips
    /// nor repeats one.
    done_key: &'static str,
    /// Ends the dedupe keys. A week and a month can begin on the same day.
    key_suffix: &'static str,
}

/// The period whose recap is to be made on `today`, if any: the week before
/// the latest Monday, or the month before, up to the 7th.
fn period_due(frequency: RekapFrequency, today: Date) -> Option<Period> {
    if !billing::YEARS.contains(&today.year()) {
        return None;
    }
    match frequency {
        RekapFrequency::Mati => None,
        RekapFrequency::Mingguan => {
            // Never more than `CATCH_UP_DAYS` ago.
            let since_monday = today.weekday().number_days_from_monday();
            let monday = today - Duration::days(since_monday.into());
            let from = monday - Duration::days(7);
            let to = monday - Duration::days(1);
            let first = date_label(&from.to_string());
            let without_year = first.rsplit_once(' ').map_or(first.as_str(), |(d, _)| d);
            Some(Period {
                from,
                to,
                label: format!("minggu {without_year} – {}", date_label(&to.to_string())),
                done_key: "wa_last_hafalan_mingguan",
                key_suffix: "",
            })
        }
        RekapFrequency::Bulanan => {
            if today.day() > 1 + CATCH_UP_DAYS {
                return None;
            }
            let to = today.replace_day(1).ok()?.previous_day()?;
            let from = to.replace_day(1).ok()?;
            Some(Period {
                from,
                to,
                label: format!("bulan {}", clock::period_label(&clock::period_of(from))),
                done_key: "wa_last_hafalan_bulanan",
                key_suffix: ":bulanan",
            })
        }
    }
}

/// The period to make now: due, and not done before. It is done if its marker
/// is its first day or a later one, as after a change of the time zone. A marker
/// after `today` was left by a PC clock that was ahead, and is ignored.
async fn period_to_do_in(
    conn: &mut SqliteConnection,
    today: Date,
) -> anyhow::Result<Option<Period>> {
    let frequency = wa_settings::rekap_frequency_in(conn).await?;
    let Some(period) = period_due(frequency, today) else {
        return Ok(None);
    };
    let (from, today) = (period.from.to_string(), today.to_string());
    let done = settings::get_in(conn, period.done_key)
        .await?
        .is_some_and(|marker| marker >= from && marker <= today);
    Ok((!done).then_some(period))
}

/// Queues the recap of hafalan if one is due on `today`, the pondok's local
/// date: one message for every active santri with a recipient, once per week or
/// month. Returns how many messages were queued.
pub async fn hafalan_due(pool: &SqlitePool, today: Date) -> anyhow::Result<u32> {
    // All that takes long is read before the write lock is taken.
    let (period, recipients) = {
        let conn = &mut *pool.acquire().await?;
        let Some(period) = period_to_do_in(conn, today).await? else {
            return Ok(0);
        };
        (period, outbox::active_recipients_in(conn).await?)
    };
    let mut summaries = HashMap::with_capacity(recipients.len());
    for one in &recipients {
        let summary = rekap::summary_between(pool, one.santri_id, period.from, period.to).await?;
        summaries.insert(one.santri_id, summary);
    }

    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    // Another run, or a change of the frequency, may have come in between.
    let Some(period) = period_to_do_in(&mut tx, today)
        .await?
        .filter(|now| (now.done_key, now.from) == (period.done_key, period.from))
    else {
        return Ok(0);
    };
    let text = template::text_in(&mut tx, Kind::Hafalan).await?;
    let mut queued = Vec::new();
    let mut first_new = None;
    // Read again: a guardian may have stopped meanwhile.
    for one in outbox::active_recipients_in(&mut tx).await? {
        let Some(summary) = summaries.get(&one.santri_id) else {
            continue;
        };
        let values = vec![
            one.to.name.clone(),
            one.santri_name,
            period.label.clone(),
            summary.setoran.to_string(),
            money::format_number(summary.new_ayat.into()),
            summary.total.label(),
        ];
        let about = NewMessage {
            dedupe_key: Some(format!(
                "hafalan:{}:{}{}",
                one.santri_id, period.from, period.key_suffix
            )),
            santri_id: Some(one.santri_id),
            ..NewMessage::default()
        };
        let id = queue(&mut tx, Kind::Hafalan, &text, one.to, values, about).await?;
        if let Some(id) = id {
            queued.push(one.santri_id);
            first_new.get_or_insert(id);
        }
    }
    if let Some(first_new) = first_new {
        outbox::replace_recaps_in(&mut tx, &queued, first_new, period.to).await?;
    }
    settings::set_in(&mut tx, period.done_key, &period.from.to_string()).await?;
    tx.commit().await?;
    Ok(queued.len().try_into()?)
}
