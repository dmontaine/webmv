// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The admin privileges (authz-b1): the admin role is a set of twelve named privileges, any subset of which a person may hold.
//! Holding all twelve is "Full administrator", what the admin role was.  Presets are names for a set, never stored as such.

/// One admin privilege (B1).  The order here is the order of the names, which is also the sorted order shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AdminPrivilege {
    AdminGrantsAdmin,
    AgentsAdmin,
    AuditRead,
    BackupMake,
    BackupRestore,
    Breakglass,
    DbCreateDrop,
    GrantsAdmin,
    KeysAdmin,
    SettingsAdmin,
    TrustAdmin,
    UsersAdmin,
}

impl AdminPrivilege {
    /// Every privilege, in the order of their names.
    pub const ALL: [AdminPrivilege; 12] = [
        AdminPrivilege::AdminGrantsAdmin,
        AdminPrivilege::AgentsAdmin,
        AdminPrivilege::AuditRead,
        AdminPrivilege::BackupMake,
        AdminPrivilege::BackupRestore,
        AdminPrivilege::Breakglass,
        AdminPrivilege::DbCreateDrop,
        AdminPrivilege::GrantsAdmin,
        AdminPrivilege::KeysAdmin,
        AdminPrivilege::SettingsAdmin,
        AdminPrivilege::TrustAdmin,
        AdminPrivilege::UsersAdmin,
    ];

    pub fn name(self) -> &'static str {
        match self {
            AdminPrivilege::UsersAdmin => "users_admin",
            AdminPrivilege::GrantsAdmin => "grants_admin",
            AdminPrivilege::AdminGrantsAdmin => "admin_grants_admin",
            AdminPrivilege::SettingsAdmin => "settings_admin",
            AdminPrivilege::KeysAdmin => "keys_admin",
            AdminPrivilege::AuditRead => "audit_read",
            AdminPrivilege::BackupMake => "backup_make",
            AdminPrivilege::BackupRestore => "backup_restore",
            AdminPrivilege::DbCreateDrop => "db_create_drop",
            AdminPrivilege::TrustAdmin => "trust_admin",
            AdminPrivilege::Breakglass => "breakglass",
            AdminPrivilege::AgentsAdmin => "agents_admin",
        }
    }

    pub fn parse(name: &str) -> Option<AdminPrivilege> {
        AdminPrivilege::ALL.into_iter().find(|p| p.name() == name)
    }

    fn bit(self) -> u16 {
        1 << (self as u16)
    }
}

/// The releases of the privileges, oldest first: the first is the twelve of authz-b1.  A later release lists only the privileges it
/// adds; a person who held every earlier privilege is given them by the first open after the upgrade (`AdminSet::with_later_releases`).
pub const RELEASES: &[&[AdminPrivilege]] = &[&AdminPrivilege::ALL];

/// The preset names a set may be shown as (B4): `full_admin` (all twelve), `operator`, `auditor`.
pub const PRESETS: [&str; 3] = ["full_admin", "operator", "auditor"];

/// A set of admin privileges (a bit set: small, copyable, sorted by construction).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub struct AdminSet(u16);

impl AdminSet {
    pub const NONE: AdminSet = AdminSet(0);
    /// Every privilege of the list (not a literal: a later release adds to the list and so to this).
    pub const FULL: AdminSet = AdminSet(AdminSet::all_bits());

    const fn all_bits() -> u16 {
        let mut bits = 0u16;
        let mut i = 0;
        while i < AdminPrivilege::ALL.len() {
            bits |= 1 << (AdminPrivilege::ALL[i] as u16);
            i += 1;
        }
        bits
    }

    pub fn of(items: &[AdminPrivilege]) -> AdminSet {
        AdminSet(items.iter().fold(0, |a, p| a | p.bit()))
    }

    /// The set a preset name stands for.
    pub fn preset(name: &str) -> Option<AdminSet> {
        match name {
            "full_admin" => Some(AdminSet::FULL),
            "operator" => Some(AdminSet::of(&[AdminPrivilege::BackupMake])),
            "auditor" => Some(AdminSet::of(&[AdminPrivilege::AuditRead])),
            _ => None,
        }
    }

    /// The preset this set equals, `custom` for any other non-empty set, `none` for the empty one.
    pub fn preset_name(self) -> &'static str {
        if self.is_empty() {
            return "none";
        }
        PRESETS.into_iter().find(|n| AdminSet::preset(n) == Some(self)).unwrap_or("custom")
    }

    pub fn has(self, p: AdminPrivilege) -> bool {
        self.0 & p.bit() != 0
    }

    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// All twelve: Full administrator.
    pub fn is_full(self) -> bool {
        self == AdminSet::FULL
    }

    pub fn with(self, p: AdminPrivilege) -> AdminSet {
        AdminSet(self.0 | p.bit())
    }

    pub fn without(self, p: AdminPrivilege) -> AdminSet {
        AdminSet(self.0 & !p.bit())
    }

    /// What `other` holds that this does not.
    pub fn gained_by(self, other: AdminSet) -> AdminSet {
        AdminSet(other.0 & !self.0)
    }

    pub fn names(self) -> Vec<&'static str> {
        AdminPrivilege::ALL.into_iter().filter(|p| self.has(*p)).map(AdminPrivilege::name).collect()
    }

    pub fn iter(self) -> impl Iterator<Item = AdminPrivilege> {
        AdminPrivilege::ALL.into_iter().filter(move |p| self.has(*p))
    }

    /// The set after the later releases of the privileges (W9): a person who holds EVERY privilege of all earlier releases gets the
    /// ones a release adds; a person who holds only some of them gets none (the administrator gives it by hand).  `releases[0]` is the
    /// first release (the twelve), each later entry the privileges that release added.  Applied in order, so it chains.
    ///
    /// `applied` is how many releases the store has already applied (C25 d): only the releases after it are applied, so a privilege
    /// taken on purpose from a full holder never comes back at a restart.
    pub fn with_later_releases(self, applied: usize, releases: &[&[AdminPrivilege]]) -> AdminSet {
        let mut have = self;
        let mut before = AdminSet::NONE;
        for (i, release) in releases.iter().enumerate() {
            if i >= applied.max(1) && !before.is_empty() && before.0 & !have.0 == 0 {
                have = release.iter().fold(have, |s, p| s.with(*p));
            }
            before = release.iter().fold(before, |s, p| s.with(*p));
        }
        have
    }

    /// A set from names; the first unknown name is the error.
    pub fn from_names<'a>(names: impl IntoIterator<Item = &'a str>) -> Result<AdminSet, String> {
        let mut s = AdminSet::NONE;
        for n in names {
            s = s.with(AdminPrivilege::parse(n).ok_or_else(|| n.to_string())?);
        }
        Ok(s)
    }
}

/// What an admin door asks of the person (the door map, B5): any one privilege, one named privilege, or every privilege (the
/// closed default of a door the map does not name).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdminNeed {
    Any,
    One(AdminPrivilege),
    All,
}

impl Default for AdminNeed {
    /// Closed: a door nobody named asks every privilege.
    fn default() -> AdminNeed {
        AdminNeed::All
    }
}

impl AdminNeed {
    pub fn met_by(self, set: AdminSet) -> bool {
        match self {
            AdminNeed::Any => !set.is_empty(),
            AdminNeed::One(p) => set.has(p),
            AdminNeed::All => set.is_full(),
        }
    }

    /// The name the refusal and the OpenAPI mark show: the privilege, `any` or `all`.
    pub fn name(self) -> &'static str {
        match self {
            AdminNeed::Any => "any",
            AdminNeed::One(p) => p.name(),
            AdminNeed::All => "all",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use AdminPrivilege as P;

    #[test]
    fn every_list_of_privileges_is_in_byte_order() {
        assert_eq!(
            AdminSet::FULL.names(),
            ["admin_grants_admin", "agents_admin", "audit_read", "backup_make", "backup_restore", "breakglass", "db_create_drop", "grants_admin", "keys_admin", "settings_admin", "trust_admin", "users_admin"]
        );
        // whatever order a set is made in
        assert_eq!(AdminSet::of(&[P::UsersAdmin, P::AuditRead, P::AdminGrantsAdmin]).names(), ["admin_grants_admin", "audit_read", "users_admin"]);
        let mut sorted = AdminSet::FULL.names();
        sorted.sort();
        assert_eq!(sorted, AdminSet::FULL.names());
    }

    #[test]
    fn a_privilege_added_by_a_later_release_goes_to_every_holder_of_all_the_earlier_ones_and_to_nobody_else() {
        // a made-up history: the first release is two privileges, the second adds one, the third adds another
        let rel: &[&[P]] = &[&[P::UsersAdmin, P::GrantsAdmin], &[P::AuditRead], &[P::BackupMake]];
        let all_first = AdminSet::of(&[P::UsersAdmin, P::GrantsAdmin]);
        assert_eq!(all_first.with_later_releases(1, rel), AdminSet::of(&[P::UsersAdmin, P::GrantsAdmin, P::AuditRead, P::BackupMake]), "it chains");
        let part = AdminSet::of(&[P::UsersAdmin]);
        assert_eq!(part.with_later_releases(1, rel), part, "a holder of only some of the earlier privileges gets none");
        let extra = AdminSet::of(&[P::UsersAdmin, P::GrantsAdmin, P::SettingsAdmin]);
        assert!(extra.with_later_releases(1, rel).has(P::AuditRead) && extra.with_later_releases(1, rel).has(P::SettingsAdmin));
        assert_eq!(AdminSet::NONE.with_later_releases(1, rel), AdminSet::NONE, "nobody gets an administrator from an empty set");
        // a person who already chose to hold the second but not the first release's all: unchanged by the third
        let odd = AdminSet::of(&[P::UsersAdmin, P::AuditRead]);
        assert_eq!(odd.with_later_releases(1, rel), odd);
        // only the releases after the one the store last applied: a privilege taken from a full holder of release two stays taken
        let two = AdminSet::of(&[P::UsersAdmin, P::GrantsAdmin, P::AuditRead]);
        assert_eq!(two.with_later_releases(2, rel), AdminSet::of(&[P::UsersAdmin, P::GrantsAdmin, P::AuditRead, P::BackupMake]), "release three only");
        let taken = AdminSet::of(&[P::UsersAdmin, P::GrantsAdmin]);
        assert_eq!(taken.with_later_releases(3, rel), taken, "all applied: nothing returns");
        // today's one release changes nothing, whatever the set
        for s in [AdminSet::NONE, AdminSet::FULL, AdminSet::of(&[P::AuditRead])] {
            assert_eq!(s.with_later_releases(1, RELEASES), s);
        }
    }
}
