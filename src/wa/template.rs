//! The texts of the messages that the pondok starts, their placeholders, and
//! the names of the matching Meta templates.
//!
//! Every reader has an `_in` form that takes a connection, so that a message
//! can be written inside the transaction of the event that causes it.

use sqlx::{SqliteConnection, SqlitePool};

use super::settings::{self, Mode};
use crate::finance::settings as app_settings;

/// A message the pondok starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Tagihan,
    Konfirmasi,
    Ditolak,
    Hafalan,
}

impl Kind {
    pub const ALL: [Kind; 4] = [
        Kind::Tagihan,
        Kind::Konfirmasi,
        Kind::Ditolak,
        Kind::Hafalan,
    ];

    /// The value stored in `wa_outbox.kind`.
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Tagihan => "tagihan",
            Kind::Konfirmasi => "konfirmasi",
            Kind::Ditolak => "ditolak",
            Kind::Hafalan => "hafalan",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Kind::Tagihan => "Tagihan bulanan baru",
            Kind::Konfirmasi => "Konfirmasi pembayaran diterima",
            Kind::Ditolak => "Bukti transfer ditolak",
            Kind::Hafalan => "Rekap hafalan",
        }
    }

    /// The placeholders, in the order of the parameters of the Meta template.
    pub fn placeholders(self) -> &'static [&'static str] {
        match self {
            Kind::Tagihan => &["wali", "santri", "daftar", "rekening"],
            Kind::Konfirmasi => &[
                "wali", "tagihan", "santri", "nominal", "tanggal", "kuitansi",
            ],
            Kind::Ditolak => &["wali", "tanggal", "alasan"],
            Kind::Hafalan => &["wali", "santri", "periode", "setoran", "ayat", "total"],
        }
    }

    /// The text used until the pondok writes its own. In manual mode nothing
    /// answers, so none may offer an answer then.
    pub fn default_text(self, mode: Mode) -> &'static str {
        match self {
            Kind::Tagihan if mode == Mode::Manual => {
                "Assalamu'alaikum {wali}. Tagihan pondok untuk {santri}: {daftar}. \
                 Transfer ke {rekening} dengan nominal persis (termasuk kode unik)."
            }
            Kind::Tagihan => {
                "Assalamu'alaikum {wali}. Tagihan pondok untuk {santri}: {daftar}. \
                 Transfer ke {rekening} dengan nominal persis (termasuk kode unik). \
                 Balas SPP untuk melihat tagihan kapan saja."
            }
            Kind::Konfirmasi => {
                "Assalamu'alaikum {wali}. Pembayaran {tagihan} untuk {santri} sebesar {nominal} \
                 sudah kami terima pada {tanggal}. No. kuitansi {kuitansi}. \
                 Jazakumullah khairan."
            }
            Kind::Ditolak => {
                "Assalamu'alaikum {wali}. Mohon maaf, bukti transfer yang dikirim pada {tanggal} \
                 belum bisa kami terima: {alasan}. Silakan kirim ulang atau hubungi bendahara."
            }
            Kind::Hafalan => {
                "Assalamu'alaikum {wali}. Rekap hafalan {santri} {periode}: {setoran} setoran, \
                 {ayat} ayat disetor. Total hafalan {total}. Jazakumullah khairan."
            }
        }
    }

    /// Whether this is the built-in text of either mode.
    pub(super) fn is_default_text(self, text: &str) -> bool {
        Mode::ALL
            .iter()
            .any(|&mode| self.default_text(mode) == text)
    }

    /// The `app_settings` key of the pondok's own text.
    pub(super) fn text_key(self) -> String {
        format!("wa_text_{}", self.as_str())
    }

    /// The `app_settings` key of the Meta template name.
    pub(super) fn meta_key(self) -> String {
        format!("wa_meta_{}", self.as_str())
    }
}

/// The text of a message: the pondok's own, or the built-in one of the mode.
pub async fn text(pool: &SqlitePool, kind: Kind) -> anyhow::Result<String> {
    text_in(&mut *pool.acquire().await?, kind).await
}

pub async fn text_in(conn: &mut SqliteConnection, kind: Kind) -> anyhow::Result<String> {
    let own = app_settings::get_in(conn, &kind.text_key()).await?;
    match own.filter(|text| !text.is_empty()) {
        Some(own) => Ok(own),
        None => Ok(kind.default_text(settings::mode_in(conn).await?).to_owned()),
    }
}

/// The name of the template at Meta, if it has been filled in.
pub async fn meta_name(pool: &SqlitePool, kind: Kind) -> anyhow::Result<Option<String>> {
    meta_name_in(&mut *pool.acquire().await?, kind).await
}

pub async fn meta_name_in(
    conn: &mut SqliteConnection,
    kind: Kind,
) -> anyhow::Result<Option<String>> {
    Ok(app_settings::get_in(conn, &kind.meta_key())
        .await?
        .filter(|name| !name.is_empty()))
}

/// Fills in the `{name}` placeholders that have a value; the others stay as
/// written. A value is never searched for placeholders itself.
pub fn render(text: &str, values: &[(&str, String)]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        rest = &rest[open..];
        let found = values.iter().find_map(|(name, value)| {
            let after = rest[1..].strip_prefix(name)?.strip_prefix('}')?;
            Some((value, after))
        });
        match found {
            Some((value, after)) => {
                out.push_str(value);
                rest = after;
            }
            None => {
                out.push('{');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// A template parameter as Meta accepts it: one line without tabs or runs of
/// spaces. Lines are joined with `; `. Never empty: a blank value becomes `-`.
pub fn param(value: &str) -> String {
    let lines: Vec<String> = value
        .split([
            '\n', '\r', '\u{b}', '\u{c}', '\u{85}', '\u{2028}', '\u{2029}',
        ])
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|line| !line.is_empty())
        .collect();
    if lines.is_empty() {
        "-".to_owned()
    } else {
        lines.join("; ")
    }
}

/// How a stored secret is shown: `••••` and its last four characters, or only
/// `••••` when it has fewer than eight.
pub fn mask(secret: &str) -> String {
    let long_enough = secret.chars().nth(7).is_some();
    let last_four = secret
        .char_indices()
        .rev()
        .nth(3)
        .filter(|_| long_enough)
        .map_or("", |(start, _)| &secret[start..]);
    format!("••••{last_four}")
}
