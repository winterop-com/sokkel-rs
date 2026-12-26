//! Roles: an app-defined set of what an account may do.

use std::fmt;

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use thiserror::Error;

/// One thing that an account may do, as the application defines it. It is
/// usually a fieldless enum.
///
/// The crate keeps role sets and stores them by [`name`](Role::name). It
/// asks [`implies`](Role::implies) whether one role covers another. The
/// application's own checks decide what each role allows.
///
/// ```
/// use sokkel_accounts::{Role, RoleSet};
///
/// #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
/// enum Staff {
///     Editor,
///     Moderator,
///     Owner,
/// }
///
/// impl Role for Staff {
///     const ALL: &'static [Staff] = &[Staff::Editor, Staff::Moderator, Staff::Owner];
///
///     fn name(self) -> &'static str {
///         match self {
///             Staff::Editor => "editor",
///             Staff::Moderator => "moderator",
///             Staff::Owner => "owner",
///         }
///     }
///
///     // The owner may act as every other role.
///     fn implies(self, other: Staff) -> bool {
///         self == other || self == Staff::Owner
///     }
/// }
///
/// let owner = RoleSet::new([Staff::Owner]);
/// assert!(owner.allows(Staff::Moderator));
/// assert_eq!(Staff::from_name("editor"), Some(Staff::Editor));
/// ```
pub trait Role: Copy + Eq + Ord + std::hash::Hash + fmt::Debug + Send + Sync + 'static {
    /// Every role, in the order in which role sets list them. The order
    /// must agree with `Ord`.
    const ALL: &'static [Self];

    /// The role's stable name, as stored and sent. A new name for a role
    /// needs a data migration.
    fn name(self) -> &'static str;

    /// The role named `name`, if there is one.
    fn from_name(name: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|role| role.name() == name)
    }

    /// Whether this role allows what `other` may do. By default, a role
    /// implies only itself. An administrator role that may act as every
    /// other role says so here.
    fn implies(self, other: Self) -> bool {
        self == other
    }
}

/// A stored role name that is not one of the application's roles.
///
/// ```
/// # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
/// # enum R { A }
/// # impl sokkel_accounts::Role for R {
/// #     const ALL: &'static [R] = &[R::A];
/// #     fn name(self) -> &'static str { "a" }
/// # }
/// use sokkel_accounts::{RoleSet, UnknownRole};
///
/// let err = RoleSet::<R>::from_names(["a", "pilot"]).unwrap_err();
/// assert_eq!(err, UnknownRole("pilot".into()));
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Error)]
#[error("no role is named {0:?}")]
pub struct UnknownRole(pub String);

/// The roles that an account holds: each once, in order.
///
/// It can be empty. If every account of an application must hold a role,
/// the application must check that. An ability check asks it one question:
/// [`allows`](RoleSet::allows).
///
/// ```
/// # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
/// # enum Staff { Editor, Moderator, Owner }
/// # impl sokkel_accounts::Role for Staff {
/// #     const ALL: &'static [Staff] = &[Staff::Editor, Staff::Moderator, Staff::Owner];
/// #     fn name(self) -> &'static str { match self { Staff::Editor => "editor", Staff::Moderator => "moderator", Staff::Owner => "owner" } }
/// # }
/// use sokkel_accounts::RoleSet;
///
/// let mut roles = RoleSet::new([Staff::Moderator, Staff::Editor, Staff::Moderator]);
/// assert_eq!(roles.as_slice(), &[Staff::Editor, Staff::Moderator]);
///
/// assert!(roles.grant(Staff::Owner));
/// assert!(!roles.grant(Staff::Owner), "already held");
/// assert!(roles.revoke(Staff::Editor));
/// assert_eq!(roles.names(), ["moderator", "owner"]);
/// ```
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct RoleSet<R>(Vec<R>);

impl<R: Role> RoleSet<R> {
    /// These roles, in order, each once.
    ///
    /// ```
    /// # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
    /// # enum R { A, B }
    /// # impl sokkel_accounts::Role for R {
    /// #     const ALL: &'static [R] = &[R::A, R::B];
    /// #     fn name(self) -> &'static str { match self { R::A => "a", R::B => "b" } }
    /// # }
    /// use sokkel_accounts::RoleSet;
    ///
    /// assert_eq!(RoleSet::new([R::B, R::A, R::B]).as_slice(), &[R::A, R::B]);
    /// ```
    pub fn new(roles: impl IntoIterator<Item = R>) -> RoleSet<R> {
        let mut roles: Vec<R> = roles.into_iter().collect();
        roles.sort_unstable();
        roles.dedup();
        RoleSet(roles)
    }

    /// No roles.
    ///
    /// ```
    /// # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
    /// # enum R { A }
    /// # impl sokkel_accounts::Role for R {
    /// #     const ALL: &'static [R] = &[R::A];
    /// #     fn name(self) -> &'static str { "a" }
    /// # }
    /// use sokkel_accounts::RoleSet;
    ///
    /// assert!(RoleSet::<R>::empty().is_empty());
    /// ```
    pub fn empty() -> RoleSet<R> {
        RoleSet(Vec::new())
    }

    /// The roles with these names. The first name that is not a role gives
    /// an [`UnknownRole`]. It is to read roles back from storage.
    ///
    /// ```
    /// # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
    /// # enum R { A, B }
    /// # impl sokkel_accounts::Role for R {
    /// #     const ALL: &'static [R] = &[R::A, R::B];
    /// #     fn name(self) -> &'static str { match self { R::A => "a", R::B => "b" } }
    /// # }
    /// use sokkel_accounts::RoleSet;
    ///
    /// assert_eq!(RoleSet::<R>::from_names(["b", "a"])?.as_slice(), &[R::A, R::B]);
    /// # Ok::<(), sokkel_accounts::UnknownRole>(())
    /// ```
    pub fn from_names<S: AsRef<str>>(
        names: impl IntoIterator<Item = S>,
    ) -> Result<RoleSet<R>, UnknownRole> {
        let roles = names
            .into_iter()
            .map(|name| {
                let name = name.as_ref();
                R::from_name(name).ok_or_else(|| UnknownRole(name.to_owned()))
            })
            .collect::<Result<Vec<R>, UnknownRole>>()?;
        Ok(RoleSet::new(roles))
    }

    /// Whether `role` is held itself.
    ///
    /// ```
    /// # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
    /// # enum R { A, B }
    /// # impl sokkel_accounts::Role for R {
    /// #     const ALL: &'static [R] = &[R::A, R::B];
    /// #     fn name(self) -> &'static str { match self { R::A => "a", R::B => "b" } }
    /// # }
    /// use sokkel_accounts::RoleSet;
    ///
    /// assert!(RoleSet::new([R::A]).contains(R::A));
    /// assert!(!RoleSet::new([R::A]).contains(R::B));
    /// ```
    pub fn contains(&self, role: R) -> bool {
        self.0.binary_search(&role).is_ok()
    }

    /// Whether these roles allow what `role` may do: one of them
    /// [implies](Role::implies) it.
    ///
    /// ```
    /// # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
    /// # enum R { Member, Admin }
    /// # impl sokkel_accounts::Role for R {
    /// #     const ALL: &'static [R] = &[R::Member, R::Admin];
    /// #     fn name(self) -> &'static str { match self { R::Member => "member", R::Admin => "admin" } }
    /// #     fn implies(self, other: R) -> bool { self == other || self == R::Admin }
    /// # }
    /// use sokkel_accounts::RoleSet;
    ///
    /// assert!(RoleSet::new([R::Admin]).allows(R::Member));
    /// assert!(!RoleSet::new([R::Member]).allows(R::Admin));
    /// ```
    pub fn allows(&self, role: R) -> bool {
        self.0.iter().any(|held| held.implies(role))
    }

    /// Adds `role`. True if it was not held before.
    ///
    /// ```
    /// # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
    /// # enum R { A }
    /// # impl sokkel_accounts::Role for R {
    /// #     const ALL: &'static [R] = &[R::A];
    /// #     fn name(self) -> &'static str { "a" }
    /// # }
    /// use sokkel_accounts::RoleSet;
    ///
    /// let mut roles = RoleSet::empty();
    /// assert!(roles.grant(R::A));
    /// assert!(!roles.grant(R::A));
    /// ```
    pub fn grant(&mut self, role: R) -> bool {
        match self.0.binary_search(&role) {
            Ok(_) => false,
            Err(at) => {
                self.0.insert(at, role);
                true
            }
        }
    }

    /// Takes `role` away. True if it was held.
    ///
    /// ```
    /// # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
    /// # enum R { A }
    /// # impl sokkel_accounts::Role for R {
    /// #     const ALL: &'static [R] = &[R::A];
    /// #     fn name(self) -> &'static str { "a" }
    /// # }
    /// use sokkel_accounts::RoleSet;
    ///
    /// let mut roles = RoleSet::new([R::A]);
    /// assert!(roles.revoke(R::A));
    /// assert!(!roles.revoke(R::A));
    /// ```
    pub fn revoke(&mut self, role: R) -> bool {
        match self.0.binary_search(&role) {
            Ok(at) => {
                self.0.remove(at);
                true
            }
            Err(_) => false,
        }
    }

    /// The roles, in order.
    ///
    /// ```
    /// # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
    /// # enum R { A, B }
    /// # impl sokkel_accounts::Role for R {
    /// #     const ALL: &'static [R] = &[R::A, R::B];
    /// #     fn name(self) -> &'static str { match self { R::A => "a", R::B => "b" } }
    /// # }
    /// use sokkel_accounts::RoleSet;
    ///
    /// assert_eq!(RoleSet::new([R::B, R::A]).as_slice(), &[R::A, R::B]);
    /// ```
    pub fn as_slice(&self) -> &[R] {
        &self.0
    }

    /// The roles, in order.
    ///
    /// ```
    /// # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
    /// # enum R { A, B }
    /// # impl sokkel_accounts::Role for R {
    /// #     const ALL: &'static [R] = &[R::A, R::B];
    /// #     fn name(self) -> &'static str { match self { R::A => "a", R::B => "b" } }
    /// # }
    /// use sokkel_accounts::RoleSet;
    ///
    /// assert_eq!(RoleSet::new([R::B, R::A]).iter().count(), 2);
    /// ```
    pub fn iter(&self) -> impl Iterator<Item = R> + '_ {
        self.0.iter().copied()
    }

    /// Whether no role is held.
    ///
    /// ```
    /// # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
    /// # enum R { A }
    /// # impl sokkel_accounts::Role for R {
    /// #     const ALL: &'static [R] = &[R::A];
    /// #     fn name(self) -> &'static str { "a" }
    /// # }
    /// use sokkel_accounts::RoleSet;
    ///
    /// assert!(!RoleSet::new([R::A]).is_empty());
    /// ```
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// How many roles are held.
    ///
    /// ```
    /// # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
    /// # enum R { A }
    /// # impl sokkel_accounts::Role for R {
    /// #     const ALL: &'static [R] = &[R::A];
    /// #     fn name(self) -> &'static str { "a" }
    /// # }
    /// use sokkel_accounts::RoleSet;
    ///
    /// assert_eq!(RoleSet::new([R::A, R::A]).len(), 1);
    /// ```
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// The roles' names, in order, as stored.
    ///
    /// ```
    /// # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
    /// # enum R { A, B }
    /// # impl sokkel_accounts::Role for R {
    /// #     const ALL: &'static [R] = &[R::A, R::B];
    /// #     fn name(self) -> &'static str { match self { R::A => "a", R::B => "b" } }
    /// # }
    /// use sokkel_accounts::RoleSet;
    ///
    /// assert_eq!(RoleSet::new([R::B, R::A]).names(), ["a", "b"]);
    /// ```
    pub fn names(&self) -> Vec<&'static str> {
        self.0.iter().map(|role| role.name()).collect()
    }
}

impl<R: Role> Default for RoleSet<R> {
    fn default() -> RoleSet<R> {
        RoleSet::empty()
    }
}

impl<R: Role> FromIterator<R> for RoleSet<R> {
    fn from_iter<I: IntoIterator<Item = R>>(roles: I) -> RoleSet<R> {
        RoleSet::new(roles)
    }
}

impl<R: Role> fmt::Debug for RoleSet<R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_set().entries(self.0.iter()).finish()
    }
}

/// A list of role names.
impl<R: Role> Serialize for RoleSet<R> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(self.0.iter().map(|role| role.name()))
    }
}

/// A list of role names. An unknown name is an error.
impl<'de, R: Role> Deserialize<'de> for RoleSet<R> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<RoleSet<R>, D::Error> {
        let names = Vec::<String>::deserialize(deserializer)?;
        RoleSet::from_names(names).map_err(D::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
    enum Team {
        Member,
        Lead,
        Admin,
    }

    impl Role for Team {
        const ALL: &'static [Team] = &[Team::Member, Team::Lead, Team::Admin];

        fn name(self) -> &'static str {
            match self {
                Team::Member => "member",
                Team::Lead => "lead",
                Team::Admin => "admin",
            }
        }

        fn implies(self, other: Team) -> bool {
            self == other || self == Team::Admin
        }
    }

    #[test]
    fn names_round_trip() {
        for &role in Team::ALL {
            assert_eq!(Team::from_name(role.name()), Some(role));
        }
        assert_eq!(Team::from_name("owner"), None);
    }

    #[test]
    fn roles_are_sorted_once_and_admin_allows_everything() {
        let roles = RoleSet::new([Team::Admin, Team::Member, Team::Admin]);
        assert_eq!(roles.as_slice(), [Team::Member, Team::Admin]);
        assert!(roles.allows(Team::Lead));
        assert!(!roles.contains(Team::Lead));
        let member = RoleSet::new([Team::Member]);
        assert!(!member.allows(Team::Lead));
    }

    #[test]
    fn granting_and_revoking_keep_the_order() {
        let mut roles = RoleSet::new([Team::Admin]);
        assert!(roles.grant(Team::Member));
        assert!(roles.grant(Team::Lead));
        assert_eq!(roles.as_slice(), [Team::Member, Team::Lead, Team::Admin]);
        assert!(roles.revoke(Team::Lead));
        assert!(!roles.revoke(Team::Lead));
        assert_eq!(roles.names(), ["member", "admin"]);
    }

    #[test]
    fn json_is_the_names() {
        let roles = RoleSet::new([Team::Lead, Team::Member]);
        let json = serde_json::to_string(&roles).unwrap();
        assert_eq!(json, r#"["member","lead"]"#);
        assert_eq!(serde_json::from_str::<RoleSet<Team>>(&json).unwrap(), roles);
        assert!(serde_json::from_str::<RoleSet<Team>>(r#"["pilot"]"#).is_err());
    }
}
