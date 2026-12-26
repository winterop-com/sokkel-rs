//! What an access token says: who it is about, and for whom, from whom
//! and until when.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use super::KeyId;
use crate::{AccountId, Email, Role, RoleSet};

/// Who an access token is about: the signed-in account, as the service
/// that keeps the accounts knows it.
///
/// The account's id and email come from storage. Its display name and
/// phone number, if the application keeps them, come from the
/// application's own tables. Its roles are what the token lets it do
/// elsewhere (all of them, or fewer).
///
/// ```
/// # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
/// # enum Access { Member }
/// # impl sokkel_accounts::Role for Access {
/// #     const ALL: &'static [Access] = &[Access::Member];
/// #     fn name(self) -> &'static str { "member" }
/// # }
/// use sokkel_accounts::access::Subject;
/// use sokkel_accounts::{AccountId, Email, RoleSet};
///
/// let ada = Subject::new(AccountId::new(uuid::Uuid::nil()), Email::parse("ada@example.org")?)
///     .with_name("Ada Lovelace")
///     .with_phone("+47 22 00 00 00")
///     .with_roles(RoleSet::new([Access::Member]));
/// assert_eq!(ada.name.as_deref(), Some("Ada Lovelace"));
/// assert_eq!(ada.phone.as_deref(), Some("+47 22 00 00 00"));
/// # Ok::<(), sokkel_accounts::EmailError>(())
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Subject<R: Role> {
    /// The account (the `sub` claim).
    pub account: AccountId,
    /// Its email address, as typed (`email`).
    pub email: Email,
    /// The name to show for it, if any (`name`).
    pub name: Option<String>,
    /// Its phone number, if any (`phone_number`, the OpenID Connect
    /// claim), as the application keeps it. The crate does not check or
    /// change it. OpenID Connect recommends E.164 (`+4722000000`).
    pub phone: Option<String>,
    /// What it may do (`roles`, left out when empty).
    pub roles: RoleSet<R>,
}

impl<R: Role> Subject<R> {
    /// The account with this id and email, with no name, no phone number
    /// and no roles.
    ///
    /// ```
    /// # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
    /// # enum Access { Member }
    /// # impl sokkel_accounts::Role for Access {
    /// #     const ALL: &'static [Access] = &[Access::Member];
    /// #     fn name(self) -> &'static str { "member" }
    /// # }
    /// use sokkel_accounts::access::Subject;
    /// use sokkel_accounts::{AccountId, Email};
    ///
    /// let subject = Subject::<Access>::new(AccountId::new(uuid::Uuid::nil()), Email::parse("ada@example.org")?);
    /// assert!(subject.name.is_none() && subject.phone.is_none() && subject.roles.is_empty());
    /// # Ok::<(), sokkel_accounts::EmailError>(())
    /// ```
    pub fn new(account: AccountId, email: Email) -> Subject<R> {
        Subject {
            account,
            email,
            name: None,
            phone: None,
            roles: RoleSet::empty(),
        }
    }

    /// The same, with a display name.
    ///
    /// ```
    /// # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
    /// # enum Access { Member }
    /// # impl sokkel_accounts::Role for Access {
    /// #     const ALL: &'static [Access] = &[Access::Member];
    /// #     fn name(self) -> &'static str { "member" }
    /// # }
    /// use sokkel_accounts::access::Subject;
    /// use sokkel_accounts::{AccountId, Email};
    ///
    /// let subject = Subject::<Access>::new(AccountId::new(uuid::Uuid::nil()), Email::parse("ada@example.org")?)
    ///     .with_name("Ada");
    /// assert_eq!(subject.name.as_deref(), Some("Ada"));
    /// # Ok::<(), sokkel_accounts::EmailError>(())
    /// ```
    #[must_use]
    pub fn with_name(mut self, name: impl Into<String>) -> Subject<R> {
        self.name = Some(name.into());
        self
    }

    /// The same, with a phone number, which stays as it is given.
    ///
    /// ```
    /// # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
    /// # enum Access { Member }
    /// # impl sokkel_accounts::Role for Access {
    /// #     const ALL: &'static [Access] = &[Access::Member];
    /// #     fn name(self) -> &'static str { "member" }
    /// # }
    /// use sokkel_accounts::access::Subject;
    /// use sokkel_accounts::{AccountId, Email};
    ///
    /// let subject = Subject::<Access>::new(AccountId::new(uuid::Uuid::nil()), Email::parse("ada@example.org")?)
    ///     .with_phone("+4722000000");
    /// assert_eq!(subject.phone.as_deref(), Some("+4722000000"));
    /// # Ok::<(), sokkel_accounts::EmailError>(())
    /// ```
    #[must_use]
    pub fn with_phone(mut self, phone: impl Into<String>) -> Subject<R> {
        self.phone = Some(phone.into());
        self
    }

    /// The same, with these roles.
    ///
    /// ```
    /// # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
    /// # enum Access { Member }
    /// # impl sokkel_accounts::Role for Access {
    /// #     const ALL: &'static [Access] = &[Access::Member];
    /// #     fn name(self) -> &'static str { "member" }
    /// # }
    /// use sokkel_accounts::access::Subject;
    /// use sokkel_accounts::{AccountId, Email, RoleSet};
    ///
    /// let subject = Subject::new(AccountId::new(uuid::Uuid::nil()), Email::parse("ada@example.org")?)
    ///     .with_roles(RoleSet::new([Access::Member]));
    /// assert!(subject.roles.allows(Access::Member));
    /// # Ok::<(), sokkel_accounts::EmailError>(())
    /// ```
    #[must_use]
    pub fn with_roles(mut self, roles: RoleSet<R>) -> Subject<R> {
        self.roles = roles;
        self
    }
}

#[cfg(feature = "postgres")]
impl<R: Role> From<crate::postgres::Account<R>> for Subject<R> {
    /// The stored account's id, email and roles, with no name or phone
    /// number. Add these from the application with [`Subject::with_name`]
    /// and [`Subject::with_phone`].
    fn from(account: crate::postgres::Account<R>) -> Subject<R> {
        Subject {
            account: account.id(),
            email: account.email().clone(),
            name: None,
            phone: None,
            roles: account.roles().clone(),
        }
    }
}

/// What a verified access token says: who it is about, for which service,
/// from which issuer and until when.
///
/// [`Verifier::verify`] gives it. A handler behind a verifier gets it as
/// the signed-in account.
///
/// Roles are read by name. A name that the application's [`Role`] type
/// does not know is left out. Thus a service on an older version of the
/// roles gives less access, never more.
///
/// [`Verifier::verify`]: super::Verifier::verify
///
/// ```
/// # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
/// # enum Access { Member, Admin }
/// # impl sokkel_accounts::Role for Access {
/// #     const ALL: &'static [Access] = &[Access::Member, Access::Admin];
/// #     fn name(self) -> &'static str { match self { Access::Member => "member", Access::Admin => "admin" } }
/// # }
/// use sokkel_accounts::access::{Issuer, SigningKey, Subject, Verifier};
/// use sokkel_accounts::{AccountId, Email, RoleSet};
///
/// let key = SigningKey::generate();
/// let verifier = Verifier::new("https://accounts.example.org", "orders").with_key(key.public_key());
/// let issuer = Issuer::new(key, "https://accounts.example.org", ["orders"]);
///
/// let ada = Subject::new(AccountId::new(uuid::Uuid::nil()), Email::parse("ada@example.org")?)
///     .with_roles(RoleSet::new([Access::Member]));
/// let token = issuer.issue(&ada, "orders", 5)?;
///
/// let claims = verifier.verify::<Access>(token.as_str())?;
/// assert_eq!(claims.email.as_str(), "ada@example.org");
/// assert!(claims.may(Access::Member) && !claims.may(Access::Admin));
/// assert_eq!((claims.expires_at - claims.issued_at).num_minutes(), 5);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Claims<R: Role> {
    /// The account (`sub`).
    pub account: AccountId,
    /// Its email address (`email`).
    pub email: Email,
    /// Its display name, if the token has one (`name`).
    pub name: Option<String>,
    /// Its phone number, if the token has one (`phone_number`). A token
    /// issued without one, or before the claim existed, has `None`.
    pub phone: Option<String>,
    /// What it may do, of the roles this service knows (`roles`).
    pub roles: RoleSet<R>,
    /// Who issued the token (`iss`).
    pub issuer: String,
    /// The service it is for (`aud`): the verifier's.
    pub audience: String,
    /// When it was issued (`iat`).
    pub issued_at: DateTime<Utc>,
    /// When it stops being good (`exp`).
    pub expires_at: DateTime<Utc>,
    /// The key that signed it (the header's `kid`).
    pub key_id: KeyId,
}

impl<R: Role> Claims<R> {
    /// Whether the token's roles allow what `role` may do.
    ///
    /// ```
    /// # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
    /// # enum Access { Member }
    /// # impl sokkel_accounts::Role for Access {
    /// #     const ALL: &'static [Access] = &[Access::Member];
    /// #     fn name(self) -> &'static str { "member" }
    /// # }
    /// use sokkel_accounts::access::Claims;
    ///
    /// fn may_order(claims: &Claims<Access>) -> bool {
    ///     claims.may(Access::Member)
    /// }
    /// ```
    pub fn may(&self, role: R) -> bool {
        self.roles.allows(role)
    }

    /// Who the token is about, as a [`Subject`].
    ///
    /// ```
    /// # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
    /// # enum Access { Member }
    /// # impl sokkel_accounts::Role for Access {
    /// #     const ALL: &'static [Access] = &[Access::Member];
    /// #     fn name(self) -> &'static str { "member" }
    /// # }
    /// use sokkel_accounts::access::{Claims, Subject};
    ///
    /// fn who(claims: Claims<Access>) -> Subject<Access> {
    ///     claims.into_subject()
    /// }
    /// ```
    pub fn into_subject(self) -> Subject<R> {
        Subject {
            account: self.account,
            email: self.email,
            name: self.name,
            phone: self.phone,
            roles: self.roles,
        }
    }
}

#[cfg(feature = "postgres")]
impl<R: Role> From<Claims<R>> for crate::postgres::Caller<R> {
    /// The token's account and roles, as the caller of a session has them.
    /// It is for a service that takes both sessions and access tokens.
    fn from(claims: Claims<R>) -> crate::postgres::Caller<R> {
        crate::postgres::Caller {
            account: claims.account,
            roles: claims.roles,
        }
    }
}

/// The claims as they are in a token's payload.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Wire {
    pub(crate) iss: String,
    pub(crate) sub: AccountId,
    pub(crate) aud: Audience,
    pub(crate) iat: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) nbf: Option<i64>,
    pub(crate) exp: i64,
    pub(crate) email: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) name: Option<String>,
    #[serde(
        rename = "phone_number",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub(crate) phone: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) roles: Vec<String>,
}

/// `aud`: one service, or a list of them (RFC 7519 allows both; this crate
/// issues one).
#[derive(Debug, Serialize, Deserialize)]
#[serde(untagged)]
pub(crate) enum Audience {
    One(String),
    Many(Vec<String>),
}

impl Audience {
    pub(crate) fn names(&self, audience: &str) -> bool {
        match self {
            Audience::One(one) => one == audience,
            Audience::Many(many) => many.iter().any(|one| one == audience),
        }
    }
}
