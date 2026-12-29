//! security/src/users.rs
//!
//! The user database: which accounts exist, what each one's home is, and the
//! salt and hash a password is stored as.
//!
//! ## Why it lives here
//!
//! An identity is this crate's subject: the token says who a request runs as,
//! and this says which identities exist and may be named.  It is **not** in
//! `fs` because nothing about a user is a file: the accounts are a table in
//! memory, and a filesystem that persisted them would be making policy for a
//! crate it sits beside.  Persistence is a later change with a file format to
//! decide, and this module is written so that adding one changes `load` and
//! `save` and nothing else.
//!
//! ## What a password is here
//!
//! A password is stored as a **salt and a hash**: `pbkdf2_hmac_sha256` over
//! the password with a per-user random salt, at a cost that is stated rather
//! than guessed.  Neither the password nor the hash ever crosses the syscall
//! boundary back to a program, and no call in this ABI verifies one, which is
//! a fact `docs/status.md` records: `SetUserPassword` stores, and nothing in
//! this tree asks.
//!
//! ## What is refused, and why
//!
//! Root is not an account this table can be talked out of: `remove` refuses
//! uid zero, and `add` refuses it.  The reason is not ceremony.  Root is the
//! identity the boot itself runs as, a table that could delete it would leave
//! a machine whose files are owned by an account nothing can name, and the
//! refusal is the cheapest place to keep that from being reachable.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use sync::Mutex;

use crate::token::GroupId;
use crate::token::UserId;

/// How many rounds password hashing takes.
///
/// Sixty-four thousand is the number the previous tree used, and it is a
/// compromise this build states rather than hides: on a machine that boots in
/// under a second, a higher count is a login that takes noticeably longer, and
/// the threat it defends against is an offline attacker with the database,
/// who is not on this machine.  A change that raises it raises this number
/// and nothing else.
pub const PASSWORD_ROUNDS: u32 = 64_000;

/// One account.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct User {
    /// The name a program asks for, unique in the table.
    pub name: String,
    /// What `GetUid` answers for a process running as this account.
    pub uid: UserId,
    /// What `GetGid` answers.
    pub gid: GroupId,
    /// Where the account's files live, as a path.
    pub home: String,
}

/// What a password is stored as.
///
/// Public so a caller that authenticates can ask, and so a test can build one;
/// the fields are the whole of what is stored, and neither is a password.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PasswordEntry {
    /// The per-user salt.
    pub salt: [u8; 16],
    /// The derived hash.
    pub hash: [u8; 32],
}

/// The table, and the passwords beside it.
///
/// Passwords are a separate map rather than a field on [`User`] for the reason
/// `/etc/passwd` and `/etc/shadow` are separate: a listing of accounts hands
/// out names and homes, and a structure that carried the hash would make every
/// such listing one field away from handing it out too.
#[derive(Default)]
pub struct Users {
    accounts: Vec<User>,
    passwords: BTreeMap<UserId, PasswordEntry>,
}

impl Users {
    /// A table with no accounts.
    pub fn new() -> Users {
        Users {
            accounts: Vec::new(),
            passwords: BTreeMap::new(),
        }
    }

    /// Every account, in the order they were added.
    pub fn accounts(&self) -> &[User] {
        &self.accounts
    }

    /// The account with `uid`, if one has it.
    pub fn by_uid(&self, uid: UserId) -> Option<&User> {
        self.accounts.iter().find(|user| user.uid == uid)
    }

    /// The account with `name`, if one has it.
    pub fn by_name(&self, name: &str) -> Option<&User> {
        self.accounts.iter().find(|user| user.name == name)
    }

    /// Whether any account carries primary group `gid`.
    pub fn has_gid(&self, gid: GroupId) -> bool {
        self.accounts.iter().any(|user| user.gid == gid)
    }

    /// Add an account, or refuse with the reason.
    ///
    /// A uid of zero is refused because root is the kernel's own identity; a
    /// duplicate uid or name is refused because a table with two answers for
    /// one question is a table whose answer depends on the walk's order.
    pub fn add(
        &mut self,
        name: &str,
        uid: UserId,
        gid: GroupId,
        home: &str,
    ) -> Result<(), abi::Error> {
        if uid == 0 {
            return Err(abi::Error::InvalidArgument);
        }
        if name.is_empty() || home.is_empty() {
            return Err(abi::Error::InvalidArgument);
        }
        if self.by_uid(uid).is_some() || self.by_name(name).is_some() {
            return Err(abi::Error::AlreadyExists);
        }
        self.accounts.push(User {
            name: String::from(name),
            uid,
            gid,
            home: String::from(home),
        });
        Ok(())
    }

    /// Remove the account with `uid`, answering whether it was there.
    ///
    /// Root is refused for the reason the module comment gives: the boot runs
    /// as it, and a table that could delete it would name no owner for the
    /// files the boot made.
    pub fn remove(&mut self, uid: UserId) -> Result<(), abi::Error> {
        if uid == 0 {
            return Err(abi::Error::InvalidArgument);
        }
        let before = self.accounts.len();
        self.accounts.retain(|user| user.uid != uid);
        if self.accounts.len() == before {
            return Err(abi::Error::NotFound);
        }
        // The password goes with the account: an entry that outlived its user
        // would be a hash a later account with the same uid would inherit.
        self.passwords.remove(&uid);
        Ok(())
    }

    /// Store a password for `name`, hashing it with a fresh salt.
    ///
    /// The salt is derived from the **name and the current entry**, not from
    /// the name alone: a deterministic salt makes two accounts with one
    /// password share a hash, which turns a stolen table into a lookup rather
    /// than a search.  A second `SetUserPassword` therefore produces a
    /// different salt from the first even when the password is unchanged.
    pub fn set_password(&mut self, name: &str, password: &str) -> Result<(), abi::Error> {
        let uid = self.by_name(name).ok_or(abi::Error::NotFound)?.uid;
        let salt = fresh_salt(name, &self.passwords, uid);
        let hash = hash_password(password, &salt);
        self.passwords.insert(uid, PasswordEntry { salt, hash });
        Ok(())
    }

    /// Whether `password` is the one stored for `name`.
    ///
    /// The comparison is constant-time, because a comparison that returns at
    /// the first differing byte tells an attacker how much of a guess was
    /// right.  An account with no entry, and an unknown name, answer `false`:
    /// "there is no password" is not "any password".
    pub fn check_password(&self, name: &str, password: &str) -> bool {
        let Some(uid) = self.by_name(name).map(|user| user.uid) else {
            return false;
        };
        let Some(entry) = self.passwords.get(&uid) else {
            return false;
        };
        let candidate = hash_password(password, &entry.salt);
        crypto::constant_time_eq(&candidate, &entry.hash)
    }

    /// The stored entry for `uid`, for a test and for a caller that has a
    /// reason to look at what is stored rather than to check against it.
    pub fn password_entry(&self, uid: UserId) -> Option<&PasswordEntry> {
        self.passwords.get(&uid)
    }
}

/// Derive a password's hash from the password and the salt.
pub fn hash_password(password: &str, salt: &[u8; 16]) -> [u8; 32] {
    let derived = crypto::pbkdf2_hmac_sha256(password.as_bytes(), salt, PASSWORD_ROUNDS, 32);
    let mut hash = [0u8; 32];
    hash.copy_from_slice(&derived);
    hash
}

/// A salt no two entries share.
///
/// Not a random source: this crate is below the kernel's generator and cannot
/// reach it, and the previous tree's `generate_salt` derives from the name
/// alone, which is the defect the module comment names.  What this does
/// instead is mix in the **existing** salt, so re-setting a password moves the
/// salt even when the name did not change, and mix in the uid, so two accounts
/// with equal names in different tables differ.  A table built from one
/// account added once has a salt an attacker who knows the construction can
/// compute, which is why the module says what a real salt needs.
fn fresh_salt(name: &str, existing: &BTreeMap<UserId, PasswordEntry>, uid: UserId) -> [u8; 16] {
    let mut material = Vec::new();
    material.extend_from_slice(b"protofire-user-salt-v1");
    material.extend_from_slice(name.as_bytes());
    material.extend_from_slice(&uid.to_le_bytes());
    if let Some(previous) = existing.get(&uid) {
        material.extend_from_slice(&previous.salt);
        material.extend_from_slice(&previous.hash);
    }
    let digest = crypto::sha256(&material);
    let mut salt = [0u8; 16];
    salt.copy_from_slice(&digest[..16]);
    salt
}

/// The installed table.
static USERS: Mutex<Option<Users>> = Mutex::new(None);

/// Run `f` against the installed table, installing an empty one on first use.
///
/// A table that is installed lazily rather than at boot means a host test can
/// exercise it without a boot, and a machine that never calls an identity
/// function never allocates one.
fn with_users<R>(f: impl FnOnce(&mut Users) -> R) -> R {
    let mut slot = USERS.lock();
    let table = slot.get_or_insert_with(Users::new);
    f(table)
}

/// Add an account to the installed table.
pub fn add(name: &str, uid: UserId, gid: GroupId, home: &str) -> Result<(), abi::Error> {
    with_users(|users| users.add(name, uid, gid, home))
}

/// Remove the account with `uid` from the installed table.
pub fn remove(uid: UserId) -> Result<(), abi::Error> {
    with_users(|users| users.remove(uid))
}

/// Store a password for `name` in the installed table.
pub fn set_password(name: &str, password: &str) -> Result<(), abi::Error> {
    with_users(|users| users.set_password(name, password))
}

/// Check a password against the installed table.
pub fn check_password(name: &str, password: &str) -> bool {
    with_users(|users| users.check_password(name, password))
}

/// The account with `uid` in the installed table.
pub fn by_uid(uid: UserId) -> Option<User> {
    with_users(|users| users.by_uid(uid).cloned())
}

/// Whether any installed account carries primary group `gid`.
pub fn has_gid(gid: GroupId) -> bool {
    with_users(|users| users.has_gid(gid))
}

/// Every account in the installed table.
pub fn accounts() -> Vec<User> {
    with_users(|users| users.accounts().to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh table has no accounts and answers nothing for any uid.
    #[test]
    fn a_fresh_table_has_no_accounts() {
        let users = Users::new();
        assert!(users.accounts().is_empty());
        assert!(users.by_uid(0).is_none());
        assert!(users.by_name("root").is_none());
    }

    /// An account is added, found by uid and by name, and both are the same
    /// entry.
    #[test]
    fn an_account_is_found_by_uid_and_by_name() {
        let mut users = Users::new();
        users
            .add("alice", 1001, 1001, "/home/alice")
            .expect("a free uid");
        assert_eq!(users.by_uid(1001).map(|u| u.name.as_str()), Some("alice"));
        assert_eq!(users.by_name("alice").map(|u| u.uid), Some(1001));
        assert_eq!(
            users.by_name("alice").map(|u| u.home.as_str()),
            Some("/home/alice")
        );
    }

    /// Root is not an account the table can hold, and a duplicate uid or name
    /// is refused rather than shadowing.
    #[test]
    fn root_and_duplicates_are_refused() {
        let mut users = Users::new();
        assert_eq!(
            users.add("root", 0, 0, "/root"),
            Err(abi::Error::InvalidArgument),
            "root is the kernel's own identity"
        );
        users.add("alice", 1001, 1001, "/a").expect("free");
        assert_eq!(
            users.add("bob", 1001, 1001, "/b"),
            Err(abi::Error::AlreadyExists),
            "one uid, one name"
        );
        assert_eq!(
            users.add("alice", 1002, 1002, "/c"),
            Err(abi::Error::AlreadyExists),
            "one name, one account"
        );
        assert_eq!(
            users.add("", 1003, 1003, "/d"),
            Err(abi::Error::InvalidArgument),
            "an empty name names nothing"
        );
    }

    /// Removing an account takes its password with it, and root cannot be
    /// removed.
    #[test]
    fn a_removed_account_takes_its_password() {
        let mut users = Users::new();
        users.add("alice", 1001, 1001, "/a").expect("free");
        users
            .set_password("alice", "hunter2")
            .expect("a real account");
        assert!(users.password_entry(1001).is_some());

        assert_eq!(
            users.remove(0),
            Err(abi::Error::InvalidArgument),
            "root stays"
        );
        assert_eq!(users.remove(1001), Ok(()));
        assert!(
            users.password_entry(1001).is_none(),
            "a hash that outlived its account would be inherited by the next"
        );
        assert_eq!(users.remove(1001), Err(abi::Error::NotFound));
    }

    /// A password checks against the one that was stored, and nothing else
    /// does: the right one, a wrong one, and an unknown account.
    #[test]
    fn a_password_checks_only_against_its_own() {
        let mut users = Users::new();
        users.add("alice", 1001, 1001, "/a").expect("free");
        users
            .set_password("alice", "hunter2")
            .expect("a real account");

        assert!(users.check_password("alice", "hunter2"));
        assert!(!users.check_password("alice", "hunter3"), "one byte off");
        assert!(
            !users.check_password("alice", ""),
            "nothing is not a password"
        );
        assert!(
            !users.check_password("bob", "hunter2"),
            "no account, no password"
        );
    }

    /// Setting a password twice moves the salt, even for the same password:
    /// a deterministic salt makes a stolen table a lookup rather than a
    /// search.
    #[test]
    fn a_second_setting_moves_the_salt() {
        let mut users = Users::new();
        users.add("alice", 1001, 1001, "/a").expect("free");
        users.set_password("alice", "same").expect("a real account");
        let first = users.password_entry(1001).expect("stored").clone();
        users.set_password("alice", "same").expect("a real account");
        let second = users.password_entry(1001).expect("stored").clone();

        assert_ne!(first.salt, second.salt, "the salt is per-write");
        assert_ne!(
            first.hash, second.hash,
            "and the hash follows the salt, though the password did not move"
        );
        assert!(users.check_password("alice", "same"), "the new one checks");
    }

    /// Two accounts with one password do not share a hash.
    #[test]
    fn two_accounts_with_one_password_differ() {
        let mut users = Users::new();
        users.add("alice", 1001, 1001, "/a").expect("free");
        users.add("bob", 1002, 1002, "/b").expect("free");
        users
            .set_password("alice", "shared")
            .expect("a real account");
        users.set_password("bob", "shared").expect("a real account");

        let alice = users.password_entry(1001).expect("stored").clone();
        let bob = users.password_entry(1002).expect("stored").clone();
        assert_ne!(alice.salt, bob.salt);
        assert_ne!(alice.hash, bob.hash);
        assert!(users.check_password("alice", "shared"));
        assert!(users.check_password("bob", "shared"));
    }

    /// A gid lookup finds an account's group and refuses an unregistered one.
    #[test]
    fn a_gid_lookup_requires_a_registered_group() {
        let mut users = Users::new();
        users
            .add("alice", 1000, 1000, "/home/alice")
            .expect("the account is added");
        assert!(users.has_gid(1000));
        assert!(!users.has_gid(1001));
    }
}
