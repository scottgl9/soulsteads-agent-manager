//! Owner setup for the loopback web console. The private host API key remains
//! independently available to trusted local CLI clients.
#[path = "../vendor/soulsteads-platform/owner_input.rs"]
mod owner_input;

use crate::identity::Error as AuthError;
use crate::identity::factors::{Engine, Factors, Manage, Start, Subject, Verify};
use crate::identity::mfa_policy::{Policy as MfaPolicy, State as MfaState};
use anyhow::{Result, ensure};
use argon2::{Argon2, PasswordHash, PasswordHasher, PasswordVerifier, password_hash::SaltString};
pub(crate) use owner_input::{valid_password, valid_username};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use subtle::ConstantTimeEq;
use uuid::Uuid;

const ACCOUNT: &str = "owner-account.json";
const SETUP_REQUIRED: &str = "owner-setup-required";
const ENROLLMENT_REQUIRED: &str = "owner-enrollment-required";
const ENROLLMENT_RECORD: &str = "owner-enrollment.json";
const LOCAL_SETUP: &str = "owner-local-setup";
const ENROLLMENT_LOCK: &str = "owner-enrollment.lock";
const ENROLLMENT_TTL: u64 = 30 * 60;
pub(crate) const TTL: Duration = Duration::from_secs(60 * 60 * 8);
pub(crate) const SESSION_PREFIX: &str = "owner.";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Account {
    username: String,
    hash: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    factors: Option<Factors>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mfa: Option<MfaState>,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Setup {
    Legacy,
    Required,
    Enrollment,
    Account,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Credentials {
    pub username: String,
    pub password: Option<String>,
    #[serde(default)]
    pub generate: bool,
}

pub(crate) fn private_root(root: &Path) -> Result<()> {
    let meta = root.symlink_metadata()?;
    ensure!(
        meta.is_dir() && meta.uid() == crate::policy_edit::owner_uid() && meta.mode() & 0o077 == 0,
        "use an owned private manager directory (0700)"
    );
    Ok(())
}

pub(crate) fn open_private(root: &Path, name: &str) -> Result<Option<fs::File>> {
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(root.join(name))
    {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let meta = file.metadata()?;
    ensure!(
        meta.is_file()
            && meta.uid() == crate::policy_edit::owner_uid()
            && meta.mode() & 0o077 == 0
            && meta.nlink() == 1
            && meta.len() <= if name == ACCOUNT { 128 * 1024 } else { 4096 },
        "invalid private owner state"
    );
    Ok(Some(file))
}

pub(crate) fn account(root: &Path) -> Result<Option<Account>> {
    let Some(file) = open_private(root, ACCOUNT)? else {
        return Ok(None);
    };
    let value: Account = serde_json::from_reader(file.take(128 * 1024 + 1))?;
    ensure!(
        valid_username(&value.username) && PasswordHash::new(&value.hash).is_ok(),
        "invalid private owner state"
    );
    Ok(Some(value))
}

pub(crate) fn setup(root: &Path) -> Result<Setup> {
    Ok(if account(root)?.is_some() {
        Setup::Account
    } else if open_private(root, ENROLLMENT_REQUIRED)?.is_some()
        || open_private(root, ENROLLMENT_RECORD)?.is_some()
    {
        // Missing or expired enrollment proof never falls back to API-key setup.
        Setup::Enrollment
    } else if open_private(root, SETUP_REQUIRED)?.is_some() {
        Setup::Required
    } else {
        Setup::Legacy
    })
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Enrollment {
    digest: [u8; 32],
    issued_at: u64,
    expires_at: u64,
}

fn unix_seconds() -> Result<u64> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())
}

// Serialize host issuance, terminal setup and browser account publication
// across processes. The private directory is still owned by the OS operator.
fn enrollment_lock(root: &Path) -> Result<fs::File> {
    private_root(root)?;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(root.join(ENROLLMENT_LOCK))?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file()
            && meta.uid() == crate::policy_edit::owner_uid()
            && meta.mode() & 0o077 == 0
            && meta.nlink() == 1,
        "invalid private owner state"
    );
    file.lock()?;
    Ok(file)
}

/// Explicit host-only issuance/reissue, never available after owner creation.
/// Only the verifier and deadline are persisted, not the displayed code.
pub(crate) fn issue_enrollment(root: &Path) -> Result<String> {
    let _lock = enrollment_lock(root)?;
    ensure!(account(root)?.is_none(), "owner account already exists");
    if open_private(root, ENROLLMENT_REQUIRED)?.is_none() {
        let marker = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(root.join(ENROLLMENT_REQUIRED))?;
        marker.sync_all()?;
        fs::File::open(root)?.sync_all()?;
    }
    write_enrollment(root, Uuid::new_v4().simple().to_string())
}

fn write_enrollment(root: &Path, code: String) -> Result<String> {
    let now = unix_seconds()?;
    let record = Enrollment {
        digest: Sha256::digest(code.as_bytes()).into(),
        issued_at: now,
        expires_at: now
            .checked_add(ENROLLMENT_TTL)
            .ok_or_else(|| anyhow::anyhow!("invalid clock"))?,
    };
    let mut temp = tempfile::Builder::new()
        .prefix(".owner-enrollment-")
        .tempfile_in(root)?;
    temp.write_all(&serde_json::to_vec(&record)?)?;
    temp.as_file().sync_all()?;
    temp.persist(root.join(ENROLLMENT_RECORD))
        .map_err(|_| anyhow::anyhow!("could not publish enrollment proof"))?;
    fs::File::open(root)?.sync_all()?;
    Ok(code)
}

/// Prepare a local first-install invitation; existing enrollment is never replaced.
pub(crate) fn prepare_local_setup(root: &Path, port: u16) -> Result<()> {
    let _lock = enrollment_lock(root)?;
    ensure!(account(root)?.is_none(), "owner account already exists");
    ensure!(
        open_private(root, ENROLLMENT_REQUIRED)?.is_some()
            && open_private(root, ENROLLMENT_RECORD)?.is_none()
            && open_private(root, LOCAL_SETUP)?.is_none(),
        "local setup requires a fresh installation"
    );
    let ticket = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    write_enrollment(root, ticket.clone())?;
    crate::local_registration::publish(root, port, &ticket, "manager")?;
    let marker = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(root.join(LOCAL_SETUP))?;
    marker.sync_all()?;
    fs::File::open(root)?.sync_all()?;
    Ok(())
}

pub(crate) fn local_setup_pending(root: &Path) -> Result<bool> {
    Ok(setup(root)? == Setup::Enrollment && open_private(root, LOCAL_SETUP)?.is_some())
}

fn valid_enrollment(root: &Path, proof: &str) -> Result<bool> {
    if !matches!(proof.len(), 32 | 64) || !proof.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Ok(false);
    }
    let Some(file) = open_private(root, ENROLLMENT_RECORD)? else {
        return Ok(false);
    };
    let record: Enrollment = serde_json::from_reader(file.take(4097))?;
    let now = unix_seconds()?;
    let digest: [u8; 32] = Sha256::digest(proof.as_bytes()).into();
    Ok(
        record.expires_at.checked_sub(record.issued_at) == Some(ENROLLMENT_TTL)
            && now >= record.issued_at
            && now < record.expires_at
            && bool::from(record.digest.ct_eq(&digest)),
    )
}

#[derive(Debug)]
pub(crate) enum BrowserSetupError {
    Unavailable,
    Unauthorized,
    AccountExists,
    InvalidCredentials,
}

pub(crate) fn setup_browser_account(
    root: &Path,
    credentials: &Credentials,
    legacy_key_valid: bool,
    proof: &str,
) -> std::result::Result<Option<String>, BrowserSetupError> {
    let _lock = enrollment_lock(root).map_err(|_| BrowserSetupError::Unavailable)?;
    let mode = setup(root).map_err(|_| BrowserSetupError::Unavailable)?;
    match mode {
        Setup::Account => return Err(BrowserSetupError::AccountExists),
        Setup::Enrollment => {
            if !valid_enrollment(root, proof).map_err(|_| BrowserSetupError::Unavailable)? {
                return Err(BrowserSetupError::Unauthorized);
            }
        }
        Setup::Required | Setup::Legacy => {
            if !legacy_key_valid {
                return Err(BrowserSetupError::Unauthorized);
            }
        }
    }
    // The existing durable create-once owner record is authoritative even if
    // publication succeeds and the response is lost.
    setup_account_locked(root, credentials).map_err(|_| BrowserSetupError::InvalidCredentials)
}

fn generated_password() -> String {
    Uuid::new_v4().simple().to_string()
}

pub(crate) fn setup_account(root: &Path, credentials: &Credentials) -> Result<Option<String>> {
    let _lock = enrollment_lock(root)?;
    setup_account_locked(root, credentials)
}

pub(crate) fn setup_account_from_input(root: &Path, credentials: &Credentials) -> Result<()> {
    let password = credentials
        .password
        .as_deref()
        .filter(|_| !credentials.generate)
        .ok_or_else(|| anyhow::anyhow!("supply a username and password"))?;
    let _lock = enrollment_lock(root)?;
    if account(root)?.is_some() {
        ensure!(
            verify(root, &credentials.username, password)?,
            "saved owner credentials differ"
        );
    } else {
        setup_account_locked(root, credentials)?;
    }
    Ok(())
}

fn setup_account_locked(root: &Path, credentials: &Credentials) -> Result<Option<String>> {
    private_root(root)?;
    ensure!(account(root)?.is_none(), "owner account already exists");
    ensure!(valid_username(&credentials.username), "invalid username");
    ensure!(
        credentials.generate != credentials.password.is_some(),
        "choose either a password or password generation"
    );
    let generated = credentials.generate.then(generated_password);
    let password = generated
        .as_deref()
        .or(credentials.password.as_deref())
        .unwrap();
    ensure!(
        valid_password(password),
        "password must be at least 15 characters and at most 512 bytes"
    );
    let hash = hash_password(password)?;
    let record = Account {
        username: credentials.username.clone(),
        factors: None,
        mfa: None,
        hash,
    };
    let mut temp = tempfile::Builder::new()
        .prefix(".owner-account-")
        .tempfile_in(root)?;
    temp.write_all(&serde_json::to_vec(&record)?)?;
    temp.as_file().sync_all()?;
    temp.persist_noclobber(root.join(ACCOUNT))
        .map_err(|_| anyhow::anyhow!("could not publish the new owner account"))?;
    fs::File::open(root)?.sync_all()?;
    // The durable account is the one-time-use boundary. Cleanup is best effort:
    // a lost cleanup cannot authorize a second account.
    if fs::remove_file(root.join(ENROLLMENT_RECORD)).is_ok() {
        let _ = fs::File::open(root).and_then(|directory| directory.sync_all());
    }
    Ok(generated)
}

fn account_binding(account: &Account) -> [u8; 32] {
    let mut digest = Sha256::new();
    digest.update((account.username.len() as u64).to_be_bytes());
    digest.update(account.username.as_bytes());
    digest.update(account.hash.as_bytes());
    if let Some(mfa) = &account.mfa {
        digest.update(mfa.revision.as_bytes());
    }
    if let Some(factors) = &account.factors {
        digest.update(factors.generation.as_bytes());
    }
    digest.finalize().into()
}

pub(crate) fn binding(root: &Path) -> Result<Option<[u8; 32]>> {
    Ok(account(root)?.as_ref().map(account_binding))
}

pub(crate) fn hash_password(password: &str) -> Result<String> {
    let salt = SaltString::encode_b64(Uuid::new_v4().as_bytes())
        .map_err(|_| anyhow::anyhow!("could not generate password salt"))?;
    let hash = Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map_err(|_| anyhow::anyhow!("password hashing failed"))?
        .to_string();
    Ok(hash)
}
fn password_matches(account: &Account, password: &str) -> Result<bool> {
    verify_password(&account.hash, password)
}
pub(crate) fn verify_password(encoded: &str, password: &str) -> Result<bool> {
    if password.len() > 512 {
        return Ok(false);
    }
    let hash =
        PasswordHash::new(encoded).map_err(|_| anyhow::anyhow!("invalid owner password hash"))?;
    Ok(Argon2::default()
        .verify_password(password.as_bytes(), &hash)
        .is_ok())
}

pub(crate) fn verify_binding(
    root: &Path,
    username: &str,
    password: &str,
) -> Result<Option<[u8; 32]>> {
    let Some(account) = account(root)? else {
        return Ok(None);
    };
    if username.len() > 48 {
        return Ok(None);
    }
    let matches = password_matches(&account, password)?
        && bool::from(username.as_bytes().ct_eq(account.username.as_bytes()));
    Ok(matches.then(|| account_binding(&account)))
}

pub(crate) fn verify(root: &Path, username: &str, password: &str) -> Result<bool> {
    Ok(verify_binding(root, username, password)?.is_some())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct AccountChange {
    pub current_password: String,
    pub username: String,
    pub new_password: String,
}

pub(crate) fn change_account(root: &Path, change: &AccountChange) -> Result<()> {
    ensure!(valid_username(&change.username), "invalid username");
    ensure!(
        valid_password(&change.new_password),
        "password must be at least 15 characters and at most 512 bytes"
    );
    let _lock = enrollment_lock(root)?;
    let old = account(root)?.ok_or_else(|| anyhow::anyhow!("owner account is unavailable"))?;
    ensure!(
        password_matches(&old, &change.current_password)?,
        "current password is incorrect"
    );
    let hash = hash_password(&change.new_password)?;
    let updated = Account {
        username: change.username.clone(),
        hash,
        factors: old.factors,
        mfa: old.mfa,
    };
    save_account(root, &updated)
}

fn save_account(root: &Path, updated: &Account) -> Result<()> {
    let mut temp = tempfile::Builder::new()
        .prefix(".owner-account-")
        .tempfile_in(root)?;
    let data = serde_json::to_vec(updated)?;
    ensure!(data.len() <= 128 * 1024, "owner state too large");
    temp.write_all(&data)?;
    temp.as_file().sync_all()?;
    temp.persist(root.join(ACCOUNT))
        .map_err(|_| anyhow::anyhow!("could not update owner account"))?;
    fs::File::open(root)?.sync_all()?;
    Ok(())
}

pub(crate) fn mfa_state(root: &Path) -> Result<MfaState, AuthError> {
    Ok(account(root)
        .map_err(|_| AuthError::Unavailable)?
        .ok_or(AuthError::Denied)?
        .mfa
        .unwrap_or_default())
}

pub(crate) fn save_mfa_policy(
    root: &Path,
    binding: Option<[u8; 32]>,
    revision: Uuid,
    policy: MfaPolicy,
) -> Result<MfaState, AuthError> {
    policy.validate()?;
    let _lock = enrollment_lock(root).map_err(|_| AuthError::Unavailable)?;
    let mut current = account(root)
        .map_err(|_| AuthError::Unavailable)?
        .ok_or(AuthError::Denied)?;
    if binding.is_some_and(|b| account_binding(&current) != b) {
        return Err(AuthError::Denied);
    }
    let previous = current.mfa.take().unwrap_or_default();
    if previous.revision != revision {
        return Err(AuthError::Conflict);
    }
    if previous.policy == policy {
        return Ok(previous);
    }
    let state = MfaState {
        revision: Uuid::new_v4(),
        policy,
    };
    current.mfa = Some(state.clone());
    save_account(root, &current).map_err(|_| AuthError::Unavailable)?;
    Ok(state)
}

pub(crate) fn second_step(
    root: &Path,
    engine: &Engine,
    binding: [u8; 32],
) -> Result<Option<serde_json::Value>, AuthError> {
    let account = account(root)
        .map_err(|_| AuthError::Unavailable)?
        .ok_or(AuthError::Denied)?;
    if account_binding(&account) != binding {
        return Err(AuthError::Denied);
    }
    if let Some(record) = account.factors.filter(Factors::enabled) {
        return engine
            .start(Subject::Owner(binding), &record, Start::Primary)
            .map(Some);
    }
    if account.mfa.is_some_and(|s| s.policy.owner) {
        return engine
            .require_setup(Subject::Owner(binding), false)
            .map(Some);
    }
    Ok(None)
}

pub(crate) enum SignIn {
    Challenge(serde_json::Value),
    Complete([u8; 32]),
}

pub(crate) fn verify_factor(
    root: &Path,
    engine: &Engine,
    request: Verify,
) -> Result<SignIn, AuthError> {
    let _lock = enrollment_lock(root).map_err(|_| AuthError::Unavailable)?;
    let mut account = account(root)
        .map_err(|_| AuthError::Unavailable)?
        .ok_or(AuthError::Denied)?;
    let binding = account_binding(&account);
    if let Verify::Enroll { ticket, action } = request {
        if !account.mfa.as_ref().is_some_and(|s| s.policy.owner) {
            return Err(AuthError::Denied);
        }
        let record = account.factors.get_or_insert_with(Factors::default);
        let (reply, change) = engine.setup_only(
            ticket,
            Subject::Owner(binding),
            record,
            &account.username,
            action,
        )?;
        if change.is_some() {
            save_account(root, &account).map_err(|_| AuthError::Unavailable)?;
        }
        return Ok(SignIn::Challenge(reply));
    }
    let record = account.factors.as_mut().ok_or(AuthError::Denied)?;
    match request {
        Verify::Passkey { username } if account.username == username => Ok(SignIn::Challenge(
            engine.start(Subject::Owner(binding), record, Start::PasskeyOnly)?,
        )),
        Verify::Finish { challenge, proof } => {
            let attempt = engine.attempt(challenge, proof)?;
            if attempt.subject != Subject::Owner(binding) {
                return Err(AuthError::Denied);
            }
            engine.verify(record, attempt)?;
            save_account(root, &account).map_err(|_| AuthError::Unavailable)?;
            Ok(SignIn::Complete(binding))
        }
        _ => Err(AuthError::Denied),
    }
}

pub(crate) fn manage_factor(
    root: &Path,
    engine: &Engine,
    binding: [u8; 32],
    session: &Session,
    request: Manage,
) -> Result<serde_json::Value, AuthError> {
    let _lock = enrollment_lock(root).map_err(|_| AuthError::Unavailable)?;
    let mut account = account(root)
        .map_err(|_| AuthError::Unavailable)?
        .ok_or(AuthError::Denied)?;
    if account_binding(&account) != binding {
        return Err(AuthError::Denied);
    }
    let required = account.mfa.as_ref().is_some_and(|s| s.policy.owner);
    let (result, changed) = engine.manage_protected(
        required,
        account.factors.get_or_insert_with(Factors::default),
        Subject::Owner(binding),
        &account.username,
        Sha256::digest(session.token.as_bytes()).into(),
        request,
    )?;
    if changed.is_some() {
        save_account(root, &account).map_err(|_| AuthError::Unavailable)?;
    }
    Ok(result)
}

pub(crate) fn owner_factors(root: &Path, reset: bool) -> Result<()> {
    private_root(root)?;
    let _lock = enrollment_lock(root)?;
    let mut account = account(root)?.ok_or_else(|| anyhow::anyhow!("no owner account"))?;
    if reset {
        // Always rotate the session binding, even if the last factor was removed.
        account.factors = Some(Factors::default());
        save_account(root, &account)?;
        println!("Owner factors reset. Sign in again and enroll a new factor.");
    } else {
        println!("{}", account.factors.unwrap_or_default().summary());
    }
    Ok(())
}

// Bind the transport at issuance so a desktop cookie cannot double as a
// browser bearer, or a tab token as a persistent desktop sign-in.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Transport {
    Browser,
    Desktop,
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) struct Session {
    pub token: String,
    pub transport: Transport,
}

#[derive(Default)]
pub(crate) struct Sessions(std::collections::HashMap<Session, (Instant, Setup, Option<[u8; 32]>)>);

impl Sessions {
    #[cfg(test)]
    pub(crate) fn issue(&mut self, mode: Setup, transport: Transport) -> Session {
        self.issue_bound(mode, transport, None)
    }
    pub(crate) fn issue_bound(
        &mut self,
        mode: Setup,
        transport: Transport,
        binding: Option<[u8; 32]>,
    ) -> Session {
        debug_assert!(matches!(mode, Setup::Account | Setup::Legacy));
        let now = Instant::now();
        self.0.retain(|_, (expiry, _, _)| *expiry > now);
        if self.0.len() >= 32
            && let Some(oldest) = self
                .0
                .iter()
                .min_by_key(|(_, (expiry, _, _))| *expiry)
                .map(|(key, _)| key.clone())
        {
            self.0.remove(&oldest);
        }
        let token = format!(
            "{SESSION_PREFIX}{}{}",
            Uuid::new_v4().simple(),
            Uuid::new_v4().simple()
        );
        let session = Session { token, transport };
        self.0.insert(session.clone(), (now + TTL, mode, binding));
        session
    }
    #[cfg(test)]
    pub(crate) fn active(&self, token: &Session, mode: Setup) -> bool {
        self.0.get(token).is_some_and(|(expiry, issued_mode, _)| {
            *issued_mode == mode && *expiry > Instant::now()
        })
    }
    pub(crate) fn active_bound(
        &self,
        token: &Session,
        mode: Setup,
        binding: Option<[u8; 32]>,
    ) -> bool {
        self.0
            .get(token)
            .is_some_and(|(expiry, issued_mode, issued_binding)| {
                *issued_mode == mode && *issued_binding == binding && *expiry > Instant::now()
            })
    }
    pub(crate) fn recent(&self, token: &Session) -> bool {
        self.0.get(token).is_some_and(|(expires, _, _)| {
            *expires > Instant::now() + TTL - Duration::from_secs(300)
        })
    }
    pub(crate) fn revoke(&mut self, token: &Session) {
        self.0.remove(token);
    }
}

#[cfg(test)]
pub(crate) fn private_test_directory() -> std::io::Result<tempfile::TempDir> {
    use std::os::unix::fs::PermissionsExt;
    tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owner_change_requires_current_password_and_invalidates_old_bindings() {
        let root = private_test_directory().unwrap();
        let first = Credentials {
            username: "first".into(),
            password: Some("first synthetic password".into()),
            generate: false,
        };
        setup_account(root.path(), &first).unwrap();
        let old = verify_binding(root.path(), "first", "first synthetic password")
            .unwrap()
            .unwrap();
        let mut sessions = Sessions::default();
        let session = sessions.issue_bound(Setup::Account, Transport::Browser, Some(old));
        let saved = fs::read(root.path().join(ACCOUNT)).unwrap();
        let mut change = AccountChange {
            current_password: "wrong password".into(),
            username: "second".into(),
            new_password: "second synthetic password".into(),
        };
        assert!(change_account(root.path(), &change).is_err());
        assert_eq!(fs::read(root.path().join(ACCOUNT)).unwrap(), saved);
        change.current_password = "first synthetic password".into();
        change.username = "invalid name".into();
        assert!(change_account(root.path(), &change).is_err());
        assert_eq!(fs::read(root.path().join(ACCOUNT)).unwrap(), saved);
        change.username = "second".into();
        change_account(root.path(), &change).unwrap();
        assert!(!verify(root.path(), "first", "first synthetic password").unwrap());
        assert!(verify(root.path(), "second", "second synthetic password").unwrap());
        let record = fs::read(root.path().join(ACCOUNT)).unwrap();
        assert!(
            !record
                .windows(b"second synthetic password".len())
                .any(|part| part == b"second synthetic password")
        );
        assert!(!sessions.active_bound(&session, Setup::Account, binding(root.path()).unwrap()));
        // A login that verified the old record before rotation cannot issue a usable session afterward.
        let raced = sessions.issue_bound(Setup::Account, Transport::Browser, Some(old));
        assert!(!sessions.active_bound(&raced, Setup::Account, binding(root.path()).unwrap()));
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(root.path().join(ACCOUNT))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }

    #[test]
    fn concurrent_changes_cannot_both_use_the_same_current_password() {
        let root = private_test_directory().unwrap();
        setup_account(
            root.path(),
            &Credentials {
                username: "owner".into(),
                password: Some("a synthetic original password".into()),
                generate: false,
            },
        )
        .unwrap();
        let threads: Vec<_> = ["first", "second"]
            .into_iter()
            .map(|username| {
                let path = root.path().to_path_buf();
                std::thread::spawn(move || {
                    change_account(
                        &path,
                        &AccountChange {
                            current_password: "a synthetic original password".into(),
                            username: username.into(),
                            new_password: format!("replacement password for {username}"),
                        },
                    )
                    .is_ok()
                })
            })
            .collect();
        assert_eq!(
            threads
                .into_iter()
                .map(|thread| thread.join().unwrap())
                .filter(|success| *success)
                .count(),
            1
        );
    }

    #[test]
    fn owner_record_is_created_once_and_preserves_the_first_account() {
        let root = tempfile::tempdir().unwrap();
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let first = Credentials {
            username: "operator".into(),
            password: Some("a synthetic passphrase for the fixture".into()),
            generate: false,
        };
        let second = Credentials {
            username: "second".into(),
            password: None,
            generate: true,
        };
        assert!(matches!(setup(root.path()).unwrap(), Setup::Legacy));
        assert!(setup_account(root.path(), &first).unwrap().is_none());
        assert!(matches!(setup(root.path()).unwrap(), Setup::Account));
        let saved = fs::read(root.path().join(ACCOUNT)).unwrap();
        setup_account_from_input(root.path(), &first).unwrap();
        assert!(setup_account_from_input(root.path(), &second).is_err());
        assert!(setup_account(root.path(), &second).is_err());
        assert_eq!(fs::read(root.path().join(ACCOUNT)).unwrap(), saved);
        assert!(verify(root.path(), "operator", first.password.as_deref().unwrap()).unwrap());
        assert_eq!(
            root.path().join(ACCOUNT).metadata().unwrap().mode() & 0o777,
            0o600
        );
    }

    #[test]
    fn enrolled_setup_is_separate_from_api_key_and_reissue_invalidates_old_proof() {
        use std::os::unix::fs::PermissionsExt;
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        fs::set_permissions(root, fs::Permissions::from_mode(0o700)).unwrap();
        let creds = Credentials {
            username: "owner".into(),
            password: None,
            generate: true,
        };
        let first = issue_enrollment(root).unwrap();
        assert!(matches!(setup(root).unwrap(), Setup::Enrollment));
        let second = issue_enrollment(root).unwrap();
        assert_ne!(first, second);
        assert!(
            !fs::read_to_string(root.join(ENROLLMENT_RECORD))
                .unwrap()
                .contains(&second)
        );
        assert_eq!(
            root.join(ENROLLMENT_RECORD).metadata().unwrap().mode() & 0o777,
            0o600
        );
        for proof in ["", first.as_str()] {
            assert!(matches!(
                setup_browser_account(root, &creds, true, proof),
                Err(BrowserSetupError::Unauthorized)
            ));
        }
        assert!(account(root).unwrap().is_none());
        let mut record: Enrollment =
            serde_json::from_reader(fs::File::open(root.join(ENROLLMENT_RECORD)).unwrap()).unwrap();
        record.expires_at = unix_seconds().unwrap().saturating_sub(1);
        record.issued_at = record.expires_at.saturating_sub(ENROLLMENT_TTL);
        fs::write(
            root.join(ENROLLMENT_RECORD),
            serde_json::to_vec(&record).unwrap(),
        )
        .unwrap();
        assert!(matches!(
            setup_browser_account(root, &creds, true, &second),
            Err(BrowserSetupError::Unauthorized)
        ));
        assert!(matches!(setup(root).unwrap(), Setup::Enrollment));
        let code = issue_enrollment(root).unwrap();
        let password = setup_browser_account(root, &creds, false, &code)
            .unwrap()
            .unwrap();
        assert!(verify(root, "owner", &password).unwrap());
        assert!(!root.join(ENROLLMENT_RECORD).exists());
        assert!(matches!(
            setup_browser_account(root, &creds, true, &code),
            Err(BrowserSetupError::AccountExists)
        ));
        assert!(issue_enrollment(root).is_err());
    }

    #[test]
    fn enrollment_requires_one_owner_and_missing_proof_cannot_restore_api_key_setup() {
        use std::os::unix::fs::PermissionsExt;
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        fs::set_permissions(root, fs::Permissions::from_mode(0o700)).unwrap();
        let code = issue_enrollment(root).unwrap();
        fs::remove_file(root.join(ENROLLMENT_RECORD)).unwrap();
        let creds = Credentials {
            username: "owner".into(),
            password: None,
            generate: true,
        };
        assert!(matches!(setup(root).unwrap(), Setup::Enrollment));
        assert!(matches!(
            setup_browser_account(root, &creds, true, &code),
            Err(BrowserSetupError::Unauthorized)
        ));
        let code = issue_enrollment(root).unwrap();
        std::thread::scope(|scope| {
            let attempt = || setup_browser_account(root, &creds, false, &code);
            let a = scope.spawn(attempt);
            let b = scope.spawn(attempt);
            let results = [a.join().unwrap(), b.join().unwrap()];
            assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
            assert_eq!(
                results
                    .iter()
                    .filter(|r| matches!(r, Err(BrowserSetupError::AccountExists)))
                    .count(),
                1
            );
        });
    }

    #[test]
    fn sessions_keep_their_sign_in_mode_and_absolute_deadline() {
        let mut sessions = Sessions::default();
        let legacy = sessions.issue(Setup::Legacy, Transport::Browser);
        let expiry = sessions.0[&legacy].0;
        assert!(sessions.active(&legacy, Setup::Legacy));
        assert!(!sessions.active(&legacy, Setup::Account));
        assert!(!sessions.active(&legacy, Setup::Required));
        assert_eq!(sessions.0[&legacy].0, expiry);
        sessions.0.get_mut(&legacy).unwrap().0 = Instant::now();
        assert!(!sessions.active(&legacy, Setup::Legacy));
    }

    #[test]
    fn editing_factors_needs_a_recent_sign_in() {
        let mut sessions = Sessions::default();
        let token = sessions.issue(Setup::Account, Transport::Browser);
        assert!(sessions.recent(&token));
        sessions.0.get_mut(&token).unwrap().0 -= Duration::from_secs(301);
        assert!(sessions.active(&token, Setup::Account));
        assert!(!sessions.recent(&token));
    }

    #[test]
    fn desktop_sessions_cannot_change_transport_or_extend_their_deadline() {
        let mut sessions = Sessions::default();
        let desktop = sessions.issue(Setup::Account, Transport::Desktop);
        let browser = Session {
            token: desktop.token.clone(),
            transport: Transport::Browser,
        };
        let expires = sessions.0[&desktop].0;
        assert!(!sessions.active(&browser, Setup::Account));
        assert!(!sessions.active(&desktop, Setup::Legacy));
        assert!(sessions.active(&desktop, Setup::Account));
        assert_eq!(sessions.0[&desktop].0, expires);
        sessions.0.get_mut(&desktop).unwrap().0 = Instant::now();
        assert!(!sessions.active(&desktop, Setup::Account));
    }

    #[test]
    fn sessions_can_be_revoked_and_the_live_set_is_bounded() {
        let mut sessions = Sessions::default();
        let first = sessions.issue(Setup::Account, Transport::Browser);
        assert!(sessions.active(&first, Setup::Account));
        sessions.revoke(&first);
        assert!(!sessions.active(&first, Setup::Account));
        for _ in 0..40 {
            sessions.issue(Setup::Account, Transport::Browser);
        }
        assert_eq!(sessions.0.len(), 32);
    }
}
