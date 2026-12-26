//! Accounts and entry kinds: the program's own types, named as text.

use std::borrow::Cow;

/// A type whose values name ledger accounts.
///
/// The program chooses its accounts: an enum, a struct, or plain strings
/// such as `seller:42:earnings`. Storage keeps an account as its
/// [`key`](AccountKey::key). The key must be stable, because a new name
/// for one is a data migration. [`from_key`](AccountKey::from_key) must
/// read every key that storage writes back to the same account.
///
/// An account holds money in any number of currencies. Each balance is
/// separate: an account and a currency together have a balance. If keys
/// share a prefix (`seller:`), storage can list the balances of a group of
/// accounts in one query.
///
/// ```
/// use std::borrow::Cow;
/// use sokkel_ledger::AccountKey;
///
/// #[derive(Clone, Debug, PartialEq, Eq)]
/// enum Account {
///     Cash,
///     Revenue,
///     Seller(u64),
/// }
///
/// impl AccountKey for Account {
///     fn key(&self) -> Cow<'_, str> {
///         match self {
///             Account::Cash => "cash".into(),
///             Account::Revenue => "revenue".into(),
///             Account::Seller(id) => format!("seller:{id}").into(),
///         }
///     }
///
///     fn from_key(key: &str) -> Option<Self> {
///         match key {
///             "cash" => Some(Account::Cash),
///             "revenue" => Some(Account::Revenue),
///             _ => key.strip_prefix("seller:")?.parse().ok().map(Account::Seller),
///         }
///     }
/// }
///
/// let seller = Account::Seller(42);
/// assert_eq!(seller.key(), "seller:42");
/// assert_eq!(Account::from_key(&seller.key()), Some(seller));
/// assert_eq!(Account::from_key("seller:nobody"), None);
/// ```
pub trait AccountKey: Sized {
    /// The account's key, as storage keeps it.
    ///
    /// ```
    /// use sokkel_ledger::AccountKey;
    ///
    /// assert_eq!(String::from("assets:bank").key(), "assets:bank");
    /// ```
    fn key(&self) -> Cow<'_, str>;

    /// The account that `key` names, or `None` when it names none of this
    /// type.
    ///
    /// ```
    /// use sokkel_ledger::AccountKey;
    ///
    /// assert_eq!(String::from_key("assets:bank"), Some("assets:bank".to_owned()));
    /// ```
    fn from_key(key: &str) -> Option<Self>;
}

/// Any string is an account: the key is the string itself.
impl AccountKey for String {
    fn key(&self) -> Cow<'_, str> {
        Cow::Borrowed(self)
    }

    fn from_key(key: &str) -> Option<Self> {
        Some(key.to_owned())
    }
}

/// A type whose values say what moved money: a sale, a refund, a payout.
///
/// Storage keeps a kind as its [`name`](EntryKind::name), which must be
/// stable. It reads the kind back with
/// [`from_name`](EntryKind::from_name).
///
/// ```
/// use sokkel_ledger::EntryKind;
///
/// #[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// enum Kind {
///     Sale,
///     Refund,
/// }
///
/// impl EntryKind for Kind {
///     fn name(&self) -> &str {
///         match self {
///             Kind::Sale => "sale",
///             Kind::Refund => "refund",
///         }
///     }
///
///     fn from_name(name: &str) -> Option<Self> {
///         match name {
///             "sale" => Some(Kind::Sale),
///             "refund" => Some(Kind::Refund),
///             _ => None,
///         }
///     }
/// }
///
/// assert_eq!(Kind::from_name(Kind::Refund.name()), Some(Kind::Refund));
/// ```
pub trait EntryKind: Sized {
    /// The kind's name, as storage keeps it.
    ///
    /// ```
    /// use sokkel_ledger::EntryKind;
    ///
    /// assert_eq!(String::from("sale").name(), "sale");
    /// ```
    fn name(&self) -> &str;

    /// The kind that `name` names, or `None` when it names none of this
    /// type.
    ///
    /// ```
    /// use sokkel_ledger::EntryKind;
    ///
    /// assert_eq!(String::from_name("sale"), Some("sale".to_owned()));
    /// ```
    fn from_name(name: &str) -> Option<Self>;
}

/// Any string is a kind: the name is the string itself.
impl EntryKind for String {
    fn name(&self) -> &str {
        self
    }

    fn from_name(name: &str) -> Option<Self> {
        Some(name.to_owned())
    }
}
