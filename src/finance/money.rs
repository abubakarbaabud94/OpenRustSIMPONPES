//! Money is whole rupiah in an `i64`: formatting, input parsing and spelling out.

const MAX_AMOUNT: i64 = 1_000_000_000;

const MALFORMED: &str = "Tulis nominal dalam rupiah tanpa koma, contoh 150.000";
const NOT_POSITIVE: &str = "Nominal harus lebih dari 0";
const TOO_LARGE: &str = "Nominal terlalu besar";

/// `1250000` -> `"1.250.000"`.
pub fn format_number(amount: i64) -> String {
    let digits = amount.unsigned_abs().to_string();
    let mut out = String::new();
    if amount < 0 {
        out.push('-');
    }
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push('.');
        }
        out.push(digit);
    }
    out
}

/// `1250000` -> `"Rp 1.250.000"`.
pub fn format_rupiah(amount: i64) -> String {
    format!("Rp {}", format_number(amount))
}

/// Reads a typed amount such as `150000`, `150.000` or `Rp 150.000`. Anything
/// that could mean more than one number is refused, with a message for the user.
pub fn parse_rupiah(input: &str) -> Result<i64, &'static str> {
    let compact: String = input.chars().filter(|c| !c.is_whitespace()).collect();
    let number = compact.strip_prefix("Rp").unwrap_or(&compact);
    let (negative, number) = match number.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, number),
    };

    let all_digits = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    let mut groups = number.split('.');
    let first = groups.next().unwrap_or_default();
    let rest: Vec<&str> = groups.collect();
    let well_formed = all_digits(first)
        && rest.iter().all(|part| part.len() == 3 && all_digits(part))
        // With dots, the first group is 1 to 3 digits and does not start with 0.
        && (rest.is_empty() || (first.len() <= 3 && !first.starts_with('0')));
    if !well_formed {
        return Err(MALFORMED);
    }
    if negative {
        return Err(NOT_POSITIVE);
    }

    // Only digits are left, so parsing fails only when the number is too long.
    match number.replace('.', "").parse::<i64>() {
        Ok(0) => Err(NOT_POSITIVE),
        Ok(amount) if amount <= MAX_AMOUNT => Ok(amount),
        _ => Err(TOO_LARGE),
    }
}

const UNITS: [&str; 12] = [
    "", "satu", "dua", "tiga", "empat", "lima", "enam", "tujuh", "delapan", "sembilan", "sepuluh",
    "sebelas",
];

/// The amount in words, for receipts: `"seribu lima ratus rupiah"`.
pub fn terbilang(amount: i64) -> String {
    let words = match amount {
        0 => "nol".to_owned(),
        _ => spell(amount.unsigned_abs()),
    };
    let sign = if amount < 0 { "minus " } else { "" };
    format!("{sign}{words} rupiah")
}

/// Words for `n`; empty for zero.
fn spell(n: u64) -> String {
    // `head`, followed by the words for what remains, if anything does.
    let join = |head: String, rest: u64| match rest {
        0 => head,
        _ => format!("{head} {}", spell(rest)),
    };
    match n {
        0..=11 => UNITS[n as usize].to_owned(),
        12..=19 => format!("{} belas", spell(n - 10)),
        20..=99 => join(format!("{} puluh", spell(n / 10)), n % 10),
        100..=199 => join("seratus".to_owned(), n - 100),
        200..=999 => join(format!("{} ratus", spell(n / 100)), n % 100),
        1_000..=1_999 => join("seribu".to_owned(), n - 1_000),
        2_000..=999_999 => join(format!("{} ribu", spell(n / 1_000)), n % 1_000),
        1_000_000..=999_999_999 => join(format!("{} juta", spell(n / 1_000_000)), n % 1_000_000),
        _ => join(
            format!("{} miliar", spell(n / 1_000_000_000)),
            n % 1_000_000_000,
        ),
    }
}
