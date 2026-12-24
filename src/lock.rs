//! The lock on the data folder, so that only one program at a time works on the
//! database in it. The operating system releases it when the program ends, also
//! when it is killed or the power fails.

use std::fs::{File, TryLockError};
use std::io;

use crate::config::DataDir;

/// The file in the data folder that is locked.
const FILE: &str = "kunci";

/// Holds the data folder until dropped.
#[derive(Debug)]
pub struct DataLock(#[allow(dead_code)] File);

#[derive(Debug)]
pub enum LockError {
    /// Another program holds the folder.
    Held,
    Io(io::Error),
}

impl std::fmt::Display for LockError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LockError::Held => f.write_str("Folder data sedang dipakai program lain."),
            LockError::Io(_) => f.write_str("Folder data tidak bisa dikunci."),
        }
    }
}

impl std::error::Error for LockError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            LockError::Held => None,
            LockError::Io(error) => Some(error),
        }
    }
}

/// Locks the data folder, which must exist.
pub fn acquire(data_dir: &DataDir) -> Result<DataLock, LockError> {
    let file = File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .open(data_dir.root.join(FILE))
        .map_err(LockError::Io)?;
    match file.try_lock() {
        Ok(()) => Ok(DataLock(file)),
        Err(TryLockError::WouldBlock) => Err(LockError::Held),
        Err(TryLockError::Error(error)) => Err(LockError::Io(error)),
    }
}
