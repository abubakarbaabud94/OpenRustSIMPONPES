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

/// Removes spaces and punctuation and a leading `+`.
pub(super) fn compact(input: &str) -> String {
    let mut number: String = input
        .chars()
        .filter(|c| !c.is_whitespace() && !['-', '.', '(', ')'].contains(c))
        .collect();
    if number.starts_with('+') {
        number.remove(0);
    }
    number
}

/// [`compact`], then puts the country code
/// in place of a leading `0` or in front of a leading `8`. The result is not
/// checked, so this also serves for part of a number.
pub(super) fn to_international(input: &str) -> String {
    let number = compact(input);
    if let Some(local) = number.strip_prefix('0') {
        format!("62{local}")
    } else if number.starts_with('8') {
        format!("62{number}")
    } else {
        number
    }
}

/// The number in the stored form.
pub fn normalize(input: &str) -> Result<String, PhoneError> {
    let number = to_international(input);
    if !number.bytes().all(|b| b.is_ascii_digit()) {
        return Err(PhoneError::InvalidChars);
    }
    // Before the country code: a few digits are not a foreign number.
    if number.len() < MIN_DIGITS {
        return Err(PhoneError::TooShort);
    }
    if !number.starts_with("62") {
        return Err(PhoneError::NotIndonesian);
    }
    if number.len() > MAX_DIGITS {
        return Err(PhoneError::TooLong);
    }
    Ok(number)
}
