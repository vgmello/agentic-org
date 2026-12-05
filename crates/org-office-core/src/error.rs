use std::error::Error;
use std::fmt;

use org_proto::NameError;

#[derive(Debug)]
pub enum OfficeError {
    InvalidName(NameError),
    AlreadyExists,
    /// A value the caller gave is not acceptable (an id, a folder that does not match the
    /// office id, an `office.json` that names another office). The text is fixed, never data.
    Invalid(&'static str),
    /// Another process already runs this office from the same home directory.
    InUse,
    /// `Office::open` found no office in the folder: no `office.json`. Opening never creates one.
    NotFound,
    /// Enrollment has not installed the organization's first materialized snapshot yet.
    SnapshotPending,
    /// The replay cursor crosses unavailable, missing or duplicate organization history.
    /// Delivery adapters must request a fresh snapshot, not report a storage outage.
    SnapshotRequired,
    /// Creation found an office already in the folder (an `office.json` or a creation intent for
    /// another request), or `Office::discard` found a creation intent, an `office.json`, the host's
    /// custody marker or a file it stages one in.
    OfficeExists,
    /// The host's writer admission owner/identity did not match the opened office's canonical
    /// owner or office identity, so startup was refused before mutating companion stores.
    CustodyMismatch,
    /// Disk, database or OS failure. The cause is kept for the server's log only; `Display`
    /// never includes paths or SQL, so it is safe to show to a client.
    Storage(Box<dyn Error + Send + Sync>),
}

impl OfficeError {
    pub fn storage(cause: impl Error + Send + Sync + 'static) -> Self {
        Self::Storage(Box::new(cause))
    }
}

impl From<org_accounting::AccountingError> for OfficeError {
    fn from(error: org_accounting::AccountingError) -> Self {
        match error {
            org_accounting::AccountingError::Invalid(why) => Self::Invalid(why),
            org_accounting::AccountingError::Storage(cause) => Self::Storage(cause),
        }
    }
}

impl From<org_budgets::BudgetError> for OfficeError {
    fn from(error: org_budgets::BudgetError) -> Self {
        match error {
            org_budgets::BudgetError::Invalid(why) => Self::Invalid(why),
            org_budgets::BudgetError::Storage(cause) => Self::Storage(cause),
        }
    }
}

impl fmt::Display for OfficeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidName(reason) => write!(f, "invalid organization name: {reason}"),
            Self::AlreadyExists => f.write_str("an organization with this name already exists"),
            Self::Invalid(why) => write!(f, "invalid: {why}"),
            Self::InUse => f.write_str("the office is already running"),
            Self::NotFound => f.write_str("the office does not exist"),
            Self::SnapshotPending => f.write_str("organization snapshot is not available yet"),
            Self::SnapshotRequired => f.write_str("organization replay requires a fresh snapshot"),
            Self::OfficeExists => f.write_str("the office already exists"),
            Self::CustodyMismatch => f.write_str("protected writer admission requires recovery"),
            Self::Storage(_) => f.write_str("the office could not read or write its storage"),
        }
    }
}

impl Error for OfficeError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Storage(cause) => Some(cause.as_ref()),
            _ => None,
        }
    }
}
