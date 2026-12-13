//! What an account may do: the roles `sokkel-accounts` keeps for each
//! account. A new account is a member; `app-name grant <email> admin` makes
//! an admin.

use sokkel_accounts::Role;

/// A role an account holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Access {
    /// Writes and reads their own notes.
    Member,
    /// May do what a member may, and what is for admins only.
    Admin,
}

impl Role for Access {
    const ALL: &'static [Access] = &[Access::Member, Access::Admin];

    fn name(self) -> &'static str {
        match self {
            Access::Member => "member",
            Access::Admin => "admin",
        }
    }

    fn implies(self, other: Access) -> bool {
        self == other || self == Access::Admin
    }
}

impl Access {
    /// The role named `name`, as `grant` takes it.
    pub fn parse(name: &str) -> Option<Access> {
        Access::ALL.iter().copied().find(|r| r.name() == name.trim())
    }
}
