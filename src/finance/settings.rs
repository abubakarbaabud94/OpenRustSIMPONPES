//! Application settings, stored as text in `app_settings`, and the bank accounts
//! that transfers go to.

use serde_json::json;
use sqlx::{SqliteConnection, SqlitePool};
use time::OffsetDateTime;

use super::clock::Zone;
use crate::wa::notify;
use crate::{audit, db};

const DEFAULT_BILLING_DAY: u8 = 1;
/// The longest bank name and account holder, in characters.
const MAX_NAME_CHARS: usize = 100;

/// The stored value, or `None` if it was never set.
pub async fn get(pool: &SqlitePool, key: &str) -> anyhow::Result<Option<String>> {
    get_in(&mut *pool.acquire().await?, key).await
}

/// [`get`] on a connection, so that it can be part of a transaction.
pub async fn get_in(conn: &mut SqliteConnection, key: &str) -> anyhow::Result<Option<String>> {
    Ok(
        sqlx::query_scalar("SELECT value FROM app_settings WHERE key = ?")
            .bind(key)
            .fetch_optional(conn)
            .await?,
    )
}

/// Stores a value, replacing the old one. Takes a connection so that it can be
/// part of a transaction.
pub async fn set_in(conn: &mut SqliteConnection, key: &str, value: &str) -> anyhow::Result<()> {
    sqlx::query(
        "INSERT INTO app_settings(key, value) VALUES (?, ?) \
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
    )
    .bind(key)
    .bind(value)
    .execute(conn)
    .await?;
    Ok(())
}

/// The pondok's time zone; WIB when not set or invalid.
pub async fn zone(pool: &SqlitePool) -> anyhow::Result<Zone> {
    zone_in(&mut *pool.acquire().await?).await
}

/// [`zone`] on a connection, so that it can be part of a transaction.
pub async fn zone_in(conn: &mut SqliteConnection) -> anyhow::Result<Zone> {
    Ok(get_in(conn, "zone")
        .await?
        .and_then(|value| value.parse().ok())
        .unwrap_or(Zone::Wib))
}

/// The day of the month (1-28) on which monthly bills are created; 1 when not
/// set or invalid.
pub async fn billing_day(pool: &SqlitePool) -> anyhow::Result<u8> {
    Ok(get(pool, "billing_day")
        .await?
        .and_then(|value| value.parse().ok())
        .filter(|day| (1..=28).contains(day))
        .unwrap_or(DEFAULT_BILLING_DAY))
}

/// Stores the billing day (1-28) and the time zone.
pub async fn save_general(
    pool: &SqlitePool,
    actor: i64,
    billing_day: u8,
    zone: Zone,
) -> anyhow::Result<()> {
    anyhow::ensure!(
        (1..=28).contains(&billing_day),
        "billing day out of range: {billing_day}"
    );
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    set_in(&mut tx, "billing_day", &billing_day.to_string()).await?;
    set_in(&mut tx, "zone", zone.as_str()).await?;
    let detail = json!({ "billing_day": billing_day, "zone": zone.as_str() });
    audit::log(
        &mut *tx,
        Some(actor),
        "update",
        "finance_settings",
        None,
        detail,
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct BankAccount {
    pub id: i64,
    pub bank_name: String,
    pub account_number: String,
    pub account_holder: String,
    pub active: bool,
}

/// A checked bank account, ready to be stored.
#[derive(Debug)]
pub struct AccountInput {
    bank_name: String,
    account_number: String,
    account_holder: String,
}

impl AccountInput {
    /// Checks the typed values, or returns the message for the user. Spaces and
    /// `-` in the number are dropped.
    pub fn new(
        bank_name: &str,
        account_number: &str,
        account_holder: &str,
    ) -> Result<Self, &'static str> {
        let bank_name = bank_name.trim();
        if bank_name.is_empty() {
            return Err("Nama bank wajib diisi");
        }
        if bank_name.chars().count() > MAX_NAME_CHARS {
            return Err("Nama bank maksimal 100 karakter");
        }
        let number: String = account_number
            .chars()
            .filter(|c| !c.is_whitespace() && *c != '-')
            .collect();
        if !(5..=20).contains(&number.len()) || !number.bytes().all(|b| b.is_ascii_digit()) {
            return Err("Nomor rekening hanya boleh berisi angka");
        }
        let account_holder = account_holder.trim();
        if account_holder.is_empty() {
            return Err("Atas nama wajib diisi");
        }
        if account_holder.chars().count() > MAX_NAME_CHARS {
            return Err("Atas nama maksimal 100 karakter");
        }
        Ok(Self {
            bank_name: bank_name.to_owned(),
            account_number: number,
            account_holder: account_holder.to_owned(),
        })
    }

    fn detail(&self) -> serde_json::Value {
        json!({
            "bank_name": self.bank_name,
            "account_number": self.account_number,
            "account_holder": self.account_holder,
        })
    }
}

/// The accounts in the order they were added.
pub async fn list_accounts(
    pool: &SqlitePool,
    only_active: bool,
) -> anyhow::Result<Vec<BankAccount>> {
    Ok(sqlx::query_as(
        "SELECT id, bank_name, account_number, account_holder, active FROM bank_accounts \
         WHERE active = 1 OR ? = 0 ORDER BY id",
    )
    .bind(only_active)
    .fetch_all(pool)
    .await?)
}

/// The active account added first, the one that messages name.
pub async fn first_active_account_in(
    conn: &mut SqliteConnection,
) -> anyhow::Result<Option<BankAccount>> {
    Ok(sqlx::query_as(
        "SELECT id, bank_name, account_number, account_holder, active FROM bank_accounts \
         WHERE active = 1 ORDER BY id LIMIT 1",
    )
    .fetch_optional(conn)
    .await?)
}

pub async fn find_account(pool: &SqlitePool, id: i64) -> anyhow::Result<Option<BankAccount>> {
    Ok(sqlx::query_as(
        "SELECT id, bank_name, account_number, account_holder, active FROM bank_accounts \
         WHERE id = ?",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?)
}

/// Adds an active account as part of the caller's transaction, which should be
/// started with `BEGIN IMMEDIATE`, and returns its id.
pub async fn add_account_in(
    conn: &mut SqliteConnection,
    actor: i64,
    input: &AccountInput,
) -> anyhow::Result<i64> {
    let id = sqlx::query(
        "INSERT INTO bank_accounts(bank_name, account_number, account_holder, created_at) \
         VALUES (?, ?, ?, ?)",
    )
    .bind(&input.bank_name)
    .bind(&input.account_number)
    .bind(&input.account_holder)
    .bind(db::timestamp(OffsetDateTime::now_utc())?)
    .execute(&mut *conn)
    .await?
    .last_insert_rowid();
    audit::log(
        conn,
        Some(actor),
        "create",
        "bank_account",
        Some(id),
        input.detail(),
    )
    .await?;
    Ok(id)
}

/// Adds an account (`id` is `None`) or changes one. Returns its id, or `None` if
/// there is no account with that id.
pub async fn save_account(
    pool: &SqlitePool,
    actor: i64,
    id: Option<i64>,
    input: &AccountInput,
) -> anyhow::Result<Option<i64>> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let id = match id {
        None => add_account_in(&mut tx, actor, input).await?,
        Some(id) => {
            let changed = sqlx::query(
                "UPDATE bank_accounts SET bank_name = ?, account_number = ?, account_holder = ? \
                 WHERE id = ?",
            )
            .bind(&input.bank_name)
            .bind(&input.account_number)
            .bind(&input.account_holder)
            .bind(id)
            .execute(&mut *tx)
            .await?
            .rows_affected();
            if changed == 0 {
                return Ok(None);
            }
            audit::log(
                &mut *tx,
                Some(actor),
                "update",
                "bank_account",
                Some(id),
                input.detail(),
            )
            .await?;
            id
        }
    };
    notify::account_changed_in(&mut tx).await?;
    tx.commit().await?;
    Ok(Some(id))
}

/// Activates or deactivates an account. Returns `false` if there is none with
/// that id.
pub async fn set_account_active(
    pool: &SqlitePool,
    actor: i64,
    id: i64,
    active: bool,
) -> anyhow::Result<bool> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let number: Option<String> = sqlx::query_scalar(
        "UPDATE bank_accounts SET active = ? WHERE id = ? RETURNING account_number",
    )
    .bind(active)
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(number) = number else {
        return Ok(false);
    };
    let action = if active { "activate" } else { "deactivate" };
    let detail = json!({ "account_number": number });
    audit::log(
        &mut *tx,
        Some(actor),
        action,
        "bank_account",
        Some(id),
        detail,
    )
    .await?;
    notify::account_changed_in(&mut tx).await?;
    tx.commit().await?;
    Ok(true)
}
