//! The relay's accounts: a name, an Argon2id hash, the group copy the
//! account's Mayas share and which of them is the main. Lockout counters live in memory only, apart from
//! the stored data, so a reload of the file does not reset them.

use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::Argon2;
use maya_core::net::group::{merge_copy, GroupCopy};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Wrong passwords in a row that lock an account.
const MAX_WRONG: u32 = 5;
/// How long a locked account refuses every login.
const LOCK_FOR: Duration = Duration::from_secs(15 * 60);

/// One account: its password hash, the group copy its Mayas share and the
/// key of their main.
#[derive(Serialize, Deserialize, Clone)]
pub struct Account {
    /// The Argon2id hash of the password, never the password.
    pub hash: String,
    /// The group the account's Mayas share, once one has logged in.
    #[serde(default)]
    pub group: Option<GroupCopy>,
    /// The main's key (base64, as the group holds it): the Maya that
    /// joined, or the one the main handed over to. Only it may be
    /// reachable, have its group copy taken whole, hand over or forget.
    #[serde(default)]
    pub main: Option<String>,
    /// The version of the main's own copy the relay last took whole (the
    /// join's included), before the relay's tombstones went on it. A member
    /// the main lists with a newer generation was paired after that copy:
    /// no tombstone the relay holds takes it out again.
    #[serde(default)]
    pub main_copy: Option<u64>,
}

impl std::fmt::Debug for Account {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Account").field("group", &self.group).field("main", &self.main).field("main_copy", &self.main_copy).finish_non_exhaustive()
    }
}

/// Why a login was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginError {
    /// The name or the password is wrong.
    Wrong,
    /// Too many wrong passwords: the account is locked for a while.
    Locked,
}

/// Why a save failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaveError {
    /// Nothing was replaced: the old file is as it was.
    Unchanged(String),
    /// The new file replaced the old one, but its directory could not be
    /// synced, so a crash may still bring the old one back. What is on the
    /// disk now is the new file: the relay acts on it, but does not
    /// acknowledge the change as saved.
    Replaced(String),
}

impl From<String> for SaveError {
    fn from(e: String) -> Self {
        SaveError::Unchanged(e)
    }
}

impl From<SaveError> for String {
    fn from(e: SaveError) -> Self {
        match e {
            SaveError::Unchanged(e) | SaveError::Replaced(e) => e,
        }
    }
}

// Makes the directory sync fail, on this thread, for the tests.
#[cfg(test)]
thread_local! {
    pub(crate) static FAIL_DIR_SYNC: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Puts `dir`'s entries on the disk, so a file renamed into it survives a
/// crash.
fn sync_dir(dir: &Path) -> std::io::Result<()> {
    #[cfg(test)]
    if FAIL_DIR_SYNC.with(|f| f.get()) {
        return Err(std::io::Error::other("the directory sync failed"));
    }
    sync_entries(dir)
}

#[cfg(unix)]
fn sync_entries(dir: &Path) -> std::io::Result<()> {
    std::fs::File::open(dir)?.sync_all()
}

/// Elsewhere a directory cannot be opened to sync it: the rename is as far as it goes.
#[cfg(not(unix))]
fn sync_entries(_: &Path) -> std::io::Result<()> {
    Ok(())
}

/// The accounts file as it is stored.
#[derive(Serialize, Deserialize, Default)]
struct Stored {
    /// The accounts, by name.
    #[serde(default)]
    accounts: BTreeMap<String, Account>,
}

/// Wrong-password counts, by account name. Never persisted.
#[derive(Default, Clone)]
struct Lockouts {
    /// Per account name: wrong passwords in a row, and when a lock ends.
    by_name: BTreeMap<String, (u32, Option<Instant>)>,
}

/// The accounts in memory, with the lockout counters beside them.
#[derive(Default, Clone)]
pub struct Accounts {
    /// The accounts file this was loaded from.
    path: PathBuf,
    /// The accounts, by name.
    accounts: BTreeMap<String, Account>,
    /// Wrong-password counts; not stored.
    lockouts: Lockouts,
}

impl std::fmt::Debug for Accounts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Accounts").field("names", &self.list()).finish_non_exhaustive()
    }
}

/// The hash an unknown name is checked against, so a login for a name
/// that does not exist costs as much as one for a name that does.
fn dummy_hash() -> &'static str {
    static DUMMY: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    // A random password nobody knows; the check refuses even if it matched.
    DUMMY.get_or_init(|| hash_password(SaltString::generate(&mut argon2::password_hash::rand_core::OsRng).as_str()).unwrap_or_default())
}

/// The password check of one login, made outside any lock.
pub struct LoginCheck {
    /// The account's Argon2id hash; `None` for an unknown name, which is
    /// checked against the dummy and never passes.
    hash: Option<String>,
}

impl LoginCheck {
    /// The hash this check verifies against: the account's or the dummy.
    pub fn hash(&self) -> &str {
        self.hash.as_deref().unwrap_or_else(|| dummy_hash())
    }

    /// Runs Argon2: whether `password` is the account's.
    pub fn verify(&self, password: &str) -> bool {
        let ok = PasswordHash::new(self.hash())
            .map(|h| Argon2::default().verify_password(password.as_bytes(), &h).is_ok())
            .unwrap_or(false);
        ok && self.hash.is_some()
    }
}

/// Hashes a password with Argon2id and a fresh salt.
fn hash_password(password: &str) -> Result<String, String> {
    let salt = SaltString::generate(&mut argon2::password_hash::rand_core::OsRng);
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|h| h.to_string())
        .map_err(|e| format!("Could not hash the password: {e}"))
}

impl Accounts {
    /// Reads the accounts file; a missing file is no accounts.
    pub fn load(path: &Path) -> Result<Accounts, String> {
        let accounts = match std::fs::read_to_string(path) {
            Ok(text) => serde_json::from_str::<Stored>(&text)
                .map_err(|e| format!("{} is not valid: {e}", path.display()))?
                .accounts,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
            Err(e) => return Err(format!("Could not read {}: {e}", path.display())),
        };
        Ok(Accounts { path: path.to_path_buf(), accounts, lockouts: Lockouts::default() })
    }

    /// Takes the stored data of a freshly loaded copy, keeping the lockout
    /// counters of this one (the server calls this when the file changes).
    /// An account that is gone, or whose password changed, loses its
    /// counters: a new password set with `account password` unlocks it.
    pub fn reload_from(&mut self, fresh: Accounts) {
        let old = std::mem::replace(&mut self.accounts, fresh.accounts);
        let accounts = &self.accounts;
        self.lockouts
            .by_name
            .retain(|n, _| matches!((old.get(n), accounts.get(n)), (Some(o), Some(f)) if o.hash == f.hash));
    }

    /// Writes the accounts file, readable by its owner only: a temporary
    /// file, on the disk before it replaces the old one, then the directory
    /// synced so the replacement is on the disk too. A crash leaves one
    /// whole file or the other, and a save that returns `Ok` survives one.
    pub fn save(&self) -> Result<(), SaveError> {
        let text = serde_json::to_string_pretty(&Stored { accounts: self.accounts.clone() })
            .map_err(|e| format!("Could not write the accounts: {e}"))?;
        let dir = match self.path.parent() {
            Some(d) if !d.as_os_str().is_empty() => d.to_path_buf(),
            _ => PathBuf::from("."),
        };
        std::fs::create_dir_all(&dir).map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
        let tmp = dir.join(format!(".accounts.json.{}.tmp", std::process::id()));
        write_private(&tmp, text.as_bytes()).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            format!("Could not write {}: {e}", tmp.display())
        })?;
        std::fs::rename(&tmp, &self.path).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            format!("Could not replace {}: {e}", self.path.display())
        })?;
        sync_dir(&dir).map_err(|e| SaveError::Replaced(format!("Could not sync {}: {e}", dir.display())))
    }

    /// The accounts file this was loaded from.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Adds an account; refuses a name that is taken.
    pub fn add(&mut self, name: &str, password: &str) -> Result<(), String> {
        if self.accounts.contains_key(name) {
            return Err("That account already exists.".into());
        }
        let hash = hash_password(password)?;
        self.accounts.insert(name.to_string(), Account { hash, group: None, main: None, main_copy: None });
        Ok(())
    }

    /// Gives an existing account a new password and clears its lockout.
    pub fn set_password(&mut self, name: &str, password: &str) -> Result<(), String> {
        let hash = hash_password(password)?;
        let a = self.accounts.get_mut(name).ok_or("There is no such account.")?;
        a.hash = hash;
        self.lockouts.by_name.remove(name);
        Ok(())
    }

    /// Removes an account, its group copy and its main.
    pub fn remove(&mut self, name: &str) -> Result<(), String> {
        self.lockouts.by_name.remove(name);
        self.accounts.remove(name).map(|_| ()).ok_or_else(|| "There is no such account.".to_string())
    }

    /// The account's Argon2id hash, if the account exists.
    pub fn hash(&self, name: &str) -> Option<&str> {
        self.accounts.get(name).map(|a| a.hash.as_str())
    }

    /// The account names, in order.
    pub fn list(&self) -> Vec<String> {
        self.accounts.keys().cloned().collect()
    }

    /// Checks a password, counting wrong ones and locking after five.
    pub fn login(&mut self, name: &str, password: &str, now: Instant) -> Result<(), LoginError> {
        let check = self.begin_login(name, now)?;
        let ok = check.verify(password);
        self.finish_login(name, ok, now)
    }

    /// The first half of a login: refuses a locked account and counts this
    /// attempt as wrong until `finish_login` says otherwise, so attempts in
    /// flight at once still lock after five. The Argon2 check happens on the
    /// returned `LoginCheck`, outside any lock the caller holds. An unknown
    /// name gets a check against a dummy hash, which costs the same and
    /// never passes.
    pub fn begin_login(&mut self, name: &str, now: Instant) -> Result<LoginCheck, LoginError> {
        let Some(account) = self.accounts.get(name) else {
            return Ok(LoginCheck { hash: None });
        };
        let entry = self.lockouts.by_name.entry(name.to_string()).or_default();
        if let Some(until) = entry.1 {
            if now < until {
                return Err(LoginError::Locked);
            }
            *entry = (0, None);
        }
        if entry.0 >= MAX_WRONG {
            return Err(LoginError::Locked);
        }
        entry.0 += 1;
        Ok(LoginCheck { hash: Some(account.hash.clone()) })
    }

    /// The second half of a login: `ok` is what the `LoginCheck` found. A
    /// right password clears the count; the fifth wrong one locks the name.
    pub fn finish_login(&mut self, name: &str, ok: bool, now: Instant) -> Result<(), LoginError> {
        if !self.accounts.contains_key(name) {
            return Err(LoginError::Wrong);
        }
        let entry = self.lockouts.by_name.entry(name.to_string()).or_default();
        if ok {
            *entry = (0, None);
            return Ok(());
        }
        if entry.0 >= MAX_WRONG {
            entry.1 = Some(now + LOCK_FOR);
        }
        Err(LoginError::Wrong)
    }

    /// The group copy of an account, if it has one.
    pub fn group(&self, name: &str) -> Option<&GroupCopy> {
        self.accounts.get(name).and_then(|a| a.group.as_ref())
    }

    /// Sets the whole group copy of an account.
    pub fn set_group(&mut self, name: &str, copy: GroupCopy) {
        if let Some(a) = self.accounts.get_mut(name) {
            a.group = Some(copy);
        }
    }

    /// Takes only the removals of `copy`; never adds a member.
    pub fn merge_removals(&mut self, name: &str, copy: &GroupCopy) -> bool {
        match self.accounts.get_mut(name).and_then(|a| a.group.as_mut()) {
            Some(g) => merge_copy(g, copy),
            None => false,
        }
    }

    /// Drops the group copy of an account, and its main with it.
    pub fn forget_group(&mut self, name: &str) {
        if let Some(a) = self.accounts.get_mut(name) {
            a.group = None;
            a.main = None;
            a.main_copy = None;
        }
    }

    /// The version of the main's copy last taken whole, if one was.
    pub fn main_copy(&self, name: &str) -> Option<u64> {
        self.accounts.get(name).and_then(|a| a.main_copy)
    }

    /// Records the version of the main's copy just taken whole.
    pub fn set_main_copy(&mut self, name: &str, version: u64) {
        if let Some(a) = self.accounts.get_mut(name) {
            a.main_copy = Some(version);
        }
    }

    /// Whether `key` is a live member of the account's group.
    pub fn is_member(&self, name: &str, key: &str) -> bool {
        self.group(name).is_some_and(|g| g.members.iter().any(|m| m.key == key))
    }

    /// The key of the account's main, if it has one.
    pub fn main(&self, name: &str) -> Option<&str> {
        self.accounts.get(name).and_then(|a| a.main.as_deref())
    }

    /// Records `key` as the account's main. The last main's baseline
    /// (`main_copy`) goes with it: the new main's copies are measured
    /// against its own, so until one is taken every tombstone holds.
    pub fn set_main(&mut self, name: &str, key: &str) {
        if let Some(a) = self.accounts.get_mut(name) {
            a.main = Some(key.to_string());
            a.main_copy = None;
        }
    }

    /// Whether `key` is the account's main and still a live member.
    pub fn is_main(&self, name: &str, key: &str) -> bool {
        self.main(name) == Some(key) && self.is_member(name, key)
    }
}

/// An exclusive lock on an accounts file, held while it is read, changed
/// and written again, so the running relay and `maya-relay account` never
/// write over each other's change. Released when dropped.
pub struct FileLock {
    _file: std::fs::File,
}

/// Waits for, then takes, the lock on the accounts file at `path`: a
/// `.lock` file beside it, since the file itself is replaced on each save.
pub fn lock_file(path: &Path) -> Result<FileLock, String> {
    let lock = lock_path(path);
    if let Some(dir) = lock.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
    }
    let f = open_lock(&lock).map_err(|e| format!("Could not open {}: {e}", lock.display()))?;
    f.lock().map_err(|e| format!("Could not lock {}: {e}", lock.display()))?;
    Ok(FileLock { _file: f })
}

fn lock_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().map(|n| n.to_os_string()).unwrap_or_else(|| "accounts.json".into());
    name.push(".lock");
    path.with_file_name(name)
}

#[cfg(unix)]
fn open_lock(path: &Path) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).mode(0o600).open(path)
}

#[cfg(not(unix))]
fn open_lock(path: &Path) -> std::io::Result<std::fs::File> {
    std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).open(path)
}

/// Writes a file that only its owner can read, and syncs it to the disk.
#[cfg(unix)]
fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(path)?;
    f.write_all(bytes)?;
    f.sync_all()
}

/// Writes a file that only its owner can read, and syncs it to the disk.
#[cfg(not(unix))]
fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut f = std::fs::File::create(path)?;
    f.write_all(bytes)?;
    f.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;
    use maya_core::config::PairedAssistant;

    const PW: &str = "correct horse battery";

    fn member(key: &str) -> PairedAssistant {
        PairedAssistant {
            id: format!("id-{key}"),
            name: key.into(),
            hostname: String::new(),
            platform: "macos".into(),
            key: key.into(),
            address: String::new(),
            last_seen: None,
            mirror: true,
            generation: 1,
        }
    }

    fn copy(members: &[&str], removed: &[&str], version: u64) -> GroupCopy {
        GroupCopy {
            version,
            members: members.iter().map(|k| member(k)).collect(),
            removed: removed.iter().map(|k| member(k)).collect(),
            relay: None,
        }
    }

    #[test]
    fn the_file_lock_keeps_a_second_writer_waiting_until_it_is_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("accounts.json");
        let held = lock_file(&path).unwrap();
        let other = open_lock(&lock_path(&path)).unwrap();
        assert!(matches!(other.try_lock(), Err(std::fs::TryLockError::WouldBlock)), "a second writer waits");
        drop(held);
        assert!(other.try_lock().is_ok(), "and gets it once the first lets go");
        assert!(dir.path().join("accounts.json.lock").exists());
    }

    #[test]
    fn a_saved_account_loads_with_its_hash_not_its_password() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("accounts.json");
        let mut a = Accounts::load(&path).unwrap();
        a.add("tiago", PW).unwrap();
        a.save().unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains(PW));
        assert!(text.contains("$argon2id$"));
        let mut b = Accounts::load(&path).unwrap();
        assert_eq!(b.list(), vec!["tiago".to_string()]);
        assert_eq!(b.login("tiago", PW, Instant::now()), Ok(()));
        assert_eq!(b.login("tiago", "nope nope nope", Instant::now()), Err(LoginError::Wrong));
        assert_eq!(a.add("tiago", PW), Err("That account already exists.".to_string()));
    }

    #[test]
    fn a_save_whose_directory_cannot_be_synced_says_the_file_was_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("accounts.json");
        let mut a = Accounts::load(&path).unwrap();
        a.add("tiago", PW).unwrap();
        a.save().unwrap();
        a.add("ana", PW).unwrap();
        FAIL_DIR_SYNC.with(|f| f.set(true));
        let out = a.save();
        FAIL_DIR_SYNC.with(|f| f.set(false));
        assert!(matches!(out, Err(SaveError::Replaced(_))), "{out:?}");
        assert_eq!(Accounts::load(&path).unwrap().list(), vec!["ana".to_string(), "tiago".to_string()], "the new file is the one on the disk");
    }

    #[cfg(unix)]
    #[test]
    fn the_file_is_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("accounts.json");
        let mut a = Accounts::load(&path).unwrap();
        a.add("tiago", PW).unwrap();
        a.save().unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
    }

    fn one() -> Accounts {
        let mut a = Accounts::default();
        a.add("t", PW).unwrap();
        a
    }

    #[test]
    fn five_wrong_passwords_lock_the_login_for_fifteen_minutes() {
        let mut a = one();
        let now = Instant::now();
        for _ in 0..5 {
            assert_eq!(a.login("t", "wrong wrong wrong", now), Err(LoginError::Wrong));
        }
        assert_eq!(a.login("t", PW, now), Err(LoginError::Locked));
        assert_eq!(a.login("t", PW, now + Duration::from_secs(15 * 60 + 1)), Ok(()));
    }

    #[test]
    fn a_right_password_resets_the_count() {
        let mut a = one();
        let now = Instant::now();
        for _ in 0..4 {
            assert_eq!(a.login("t", "wrong wrong wrong", now), Err(LoginError::Wrong));
        }
        assert_eq!(a.login("t", PW, now), Ok(()));
        for _ in 0..4 {
            assert_eq!(a.login("t", "wrong wrong wrong", now), Err(LoginError::Wrong));
        }
        assert_eq!(a.login("t", PW, now), Ok(()));
    }

    #[test]
    fn a_reload_keeps_the_lockout() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("accounts.json");
        let mut a = Accounts::load(&path).unwrap();
        a.add("t", PW).unwrap();
        a.save().unwrap();
        let now = Instant::now();
        for _ in 0..5 {
            let _ = a.login("t", "wrong wrong wrong", now);
        }
        a.reload_from(Accounts::load(&path).unwrap());
        assert_eq!(a.login("t", PW, now), Err(LoginError::Locked));
    }

    #[test]
    fn a_reload_with_a_new_password_clears_the_lockout() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("accounts.json");
        let mut a = Accounts::load(&path).unwrap();
        a.add("t", PW).unwrap();
        a.save().unwrap();
        let now = Instant::now();
        for _ in 0..5 {
            let _ = a.login("t", "wrong wrong wrong", now);
        }
        let mut cli = Accounts::load(&path).unwrap();
        cli.set_password("t", "a brand new password").unwrap();
        cli.save().unwrap();
        a.reload_from(Accounts::load(&path).unwrap());
        assert_eq!(a.login("t", "a brand new password", now), Ok(()));
    }

    #[test]
    fn an_unknown_name_still_spends_an_argon2_check() {
        let mut a = one();
        let check = a.begin_login("nobody", Instant::now()).unwrap();
        assert!(check.hash().starts_with("$argon2id$"), "a dummy hash is verified");
        assert!(!check.verify(PW), "never accepted, whatever the password");
        assert_eq!(a.finish_login("nobody", true, Instant::now()), Err(LoginError::Wrong));
    }

    #[test]
    fn a_login_in_flight_counts_toward_the_lock() {
        let mut a = one();
        let now = Instant::now();
        let checks: Vec<LoginCheck> = (0..5).map(|_| a.begin_login("t", now).unwrap()).collect();
        assert_eq!(a.begin_login("t", now).err(), Some(LoginError::Locked), "five already in flight");
        for c in &checks {
            assert_eq!(a.finish_login("t", c.verify("wrong wrong wrong"), now), Err(LoginError::Wrong));
        }
        assert_eq!(a.login("t", PW, now), Err(LoginError::Locked));
    }

    #[test]
    fn a_tombstoned_key_is_not_a_member() {
        let mut a = one();
        a.set_group("t", copy(&["A"], &["B"], 3));
        assert!(a.is_member("t", "A"));
        assert!(!a.is_member("t", "B"));
        assert!(!a.is_member("t", "C"));
        assert!(!a.is_member("nobody", "A"));
    }

    #[test]
    fn the_main_is_saved_reloaded_and_dropped_with_the_group() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("accounts.json");
        let mut a = Accounts::load(&path).unwrap();
        a.add("t", PW).unwrap();
        assert_eq!(a.main("t"), None);
        a.set_group("t", copy(&["A", "B"], &[], 1));
        a.set_main("t", "A");
        a.save().unwrap();
        let mut b = Accounts::load(&path).unwrap();
        assert_eq!(b.main("t"), Some("A"));
        assert!(b.is_main("t", "A"));
        assert!(!b.is_main("t", "B"), "a member that is not the main");
        b.set_group("t", copy(&["B"], &["A"], 2));
        assert!(!b.is_main("t", "A"), "a removed main is no main");
        b.forget_group("t");
        assert_eq!(b.main("t"), None);
        assert_eq!(b.main("nobody"), None);
    }

    #[test]
    fn a_file_without_a_main_loads() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("accounts.json");
        std::fs::write(&path, r#"{"accounts":{"t":{"hash":"x","group":null}}}"#).unwrap();
        let a = Accounts::load(&path).unwrap();
        assert_eq!(a.list(), vec!["t".to_string()]);
        assert_eq!(a.main("t"), None);
    }

    #[test]
    fn merge_removals_never_adds() {
        let mut a = one();
        a.set_group("t", copy(&["A", "B"], &[], 2));
        let theirs = copy(&["A", "B", "C"], &["B"], 9);
        assert!(a.merge_removals("t", &theirs));
        let g = a.group("t").unwrap();
        assert!(g.members.iter().all(|m| m.key != "C"));
        assert!(!a.is_member("t", "B"));
        assert!(a.is_member("t", "A"));
        assert!(!a.merge_removals("t", &copy(&["D"], &[], 9)));
    }
}
