//! An account's id, which storage gives and an access token names.

use std::fmt;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// An account's id: a UUID (v7 when storage makes it, so ids sort by when
/// they were made). An access token names its account by it.
///
/// ```
/// use sokkel_accounts::AccountId;
/// use uuid::Uuid;
///
/// let id = AccountId::new(Uuid::nil());
/// assert_eq!(id.to_string(), "00000000-0000-0000-0000-000000000000");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct AccountId(pub(crate) Uuid);

impl AccountId {
    /// The account with this UUID.
    ///
    /// ```
    /// use sokkel_accounts::AccountId;
    ///
    /// let id = AccountId::new(uuid::Uuid::max());
    /// assert_eq!(id.uuid(), uuid::Uuid::max());
    /// ```
    pub const fn new(id: Uuid) -> AccountId {
        AccountId(id)
    }

    /// The UUID.
    ///
    /// ```
    /// use sokkel_accounts::AccountId;
    ///
    /// assert!(AccountId::new(uuid::Uuid::nil()).uuid().is_nil());
    /// ```
    pub const fn uuid(self) -> Uuid {
        self.0
    }
}

impl fmt::Display for AccountId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}
