//! WhatsApp numbers, stored as `62xxxxxxxxx`: digits only, 10 to 15 of them.

/// Why a number is not accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhoneError {
    TooShort,
    InvalidChars,
    NotIndonesian,
    TooLong,
}

const MIN_DIGITS: usize = 10;
const MAX_DIGITS: usize = 15;

/// Removes what only formats a number: spaces, punctuation, dashes of any kind
/// and the invisible marks that come along when a number is pasted.
pub(super) fn compact(input: &str) -> String {
    input
        .chars()
        .filter(|&c| {
            !c.is_whitespace()
                && !matches!(
                    c,
                    '-' | '.' | '(' | ')'
                        // Dashes and the minus sign.
                        | '\u{2010}'..='\u{2015}' | '\u{2212}'
                        // Direction marks and the byte order mark.
                        | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}'
                        | '\u{2066}'..='\u{2069}' | '\u{FEFF}'
                )
        })
        .collect()
}

/// The part after the country code of a [`compact`] number, or `None` if it is
/// not an Indonesian number.
fn national_part(number: &str) -> Option<&str> {
    let international = number
        .strip_prefix('+')
        .or_else(|| number.strip_prefix("00"));
    let part = match international {
        // A foreign code may well start with 8, so nothing is guessed here.
        Some(international) => international.strip_prefix("62")?,
        None => number
            .strip_prefix("62")
            .or_else(|| number.strip_prefix('0'))
            .or_else(|| number.starts_with('8').then_some(number))?,
    };
    // The trunk zero is not dialled after the country code.
    Some(part.strip_prefix('0').unwrap_or(part))
}

/// The number as it would be stored, if it is Indonesian, else as typed. The
/// result is not checked, so this also serves for part of a number.
pub(super) fn to_international(input: &str) -> String {
    let number = compact(input);
    match national_part(&number) {
        Some(part) => format!("62{part}"),
        None => number,
    }
}

/// The number in the stored form.
pub fn normalize(input: &str) -> Result<String, PhoneError> {
    let number = compact(input);
    let digits = number.strip_prefix('+').unwrap_or(&number);
    if !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err(PhoneError::InvalidChars);
    }
    let Some(part) = national_part(&number) else {
        // A few digits are not yet a foreign number.
        return Err(if digits.len() < MIN_DIGITS {
            PhoneError::TooShort
        } else {
            PhoneError::NotIndonesian
        });
    };
    let number = format!("62{part}");
    if number.len() < MIN_DIGITS {
        Err(PhoneError::TooShort)
    } else if number.len() > MAX_DIGITS {
        Err(PhoneError::TooLong)
    } else {
        Ok(number)
    }
}
