//! The one-time code that other devices need for the setup wizard. It only
//! lives in memory, so a restart makes a new one.

use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

const MAX_WRONG: u32 = 5;
const LOCK: Duration = Duration::from_secs(60);

#[derive(Debug, PartialEq, Eq)]
pub enum Verdict {
    Accepted,
    Wrong,
    /// This was one wrong code too many. The caller must show the new code.
    Rotated(String),
    /// Refused without looking at the code.
    Locked,
}

pub struct SetupCode(Mutex<CodeState>);

struct CodeState {
    code: Option<String>,
    wrong: u32,
    locked_until: Option<Instant>,
}

impl SetupCode {
    /// A new random six digit code.
    pub fn generate() -> SetupCode {
        SetupCode::with(Some(random_code()))
    }

    /// For an installation that is already set up: nothing is accepted.
    pub fn none() -> SetupCode {
        SetupCode::with(None)
    }

    fn with(code: Option<String>) -> SetupCode {
        SetupCode(Mutex::new(CodeState {
            code,
            wrong: 0,
            locked_until: None,
        }))
    }

    pub fn current(&self) -> Option<String> {
        self.lock().code.clone()
    }

    pub fn verify(&self, given: &str) -> Verdict {
        self.verify_at(given, Instant::now())
    }

    /// Ends a lock early, so that tests do not have to wait for it.
    #[doc(hidden)]
    pub fn end_lock(&self) {
        self.lock().locked_until = None;
    }

    fn verify_at(&self, given: &str, now: Instant) -> Verdict {
        // One lock for the check and the count, so parallel guesses are counted.
        let mut state = self.lock();
        if state.locked_until.is_some_and(|until| now < until) {
            return Verdict::Locked;
        }
        let Some(code) = &state.code else {
            return Verdict::Wrong;
        };
        if same_code(code, given) {
            return Verdict::Accepted;
        }
        state.wrong += 1;
        if state.wrong < MAX_WRONG {
            return Verdict::Wrong;
        }
        // Different from the old one, however unlikely a repeat is.
        let new = loop {
            let new = random_code();
            if Some(&new) != state.code.as_ref() {
                break new;
            }
        };
        state.code = Some(new.clone());
        state.wrong = 0;
        state.locked_until = Some(now + LOCK);
        Verdict::Rotated(new)
    }

    fn lock(&self) -> MutexGuard<'_, CodeState> {
        // Every update leaves the state usable, so a poisoned lock is too.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn random_code() -> String {
    format!("{:06}", rand::random_range(0..1_000_000))
}

/// Compares in time that depends only on the length, which is not a secret.
fn same_code(expected: &str, given: &str) -> bool {
    let difference = expected
        .bytes()
        .zip(given.bytes())
        .fold(0, |acc, (a, b)| acc | (a ^ b));
    expected.len() == given.len() && std::hint::black_box(difference) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lock_lasts_one_minute() {
        let code = SetupCode::generate();
        let start = Instant::now();
        for _ in 0..4 {
            assert_eq!(code.verify_at("salah", start), Verdict::Wrong);
        }
        let Verdict::Rotated(new) = code.verify_at("salah", start) else {
            panic!("the fifth wrong code must rotate");
        };
        assert_eq!(code.current(), Some(new.clone()));
        let almost = start + Duration::from_secs(59);
        assert_eq!(code.verify_at(&new, almost), Verdict::Locked);
        assert_eq!(code.verify_at("salah", almost), Verdict::Locked);
        let after = start + Duration::from_secs(60);
        assert_eq!(code.verify_at(&new, after), Verdict::Accepted);
        // Attempts during the lock were not counted: the count starts over.
        for _ in 0..4 {
            assert_eq!(code.verify_at("salah", after), Verdict::Wrong);
        }
        assert!(matches!(
            code.verify_at("salah", after),
            Verdict::Rotated(_)
        ));
    }

    #[test]
    fn no_code_accepts_nothing() {
        let code = SetupCode::none();
        for _ in 0..10 {
            assert_eq!(code.verify(""), Verdict::Wrong);
        }
        assert_eq!(code.current(), None);
    }
}
