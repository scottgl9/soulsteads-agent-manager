//! Shared owner and team sign-in ceremonies. Enrollment secrets are returned
//! once. The caller holds the account lock when applying a proof or change.
use super::{Error, Result};
use ring::{
    aead,
    rand::{SecureRandom, SystemRandom},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;
use webauthn_rs::prelude::*;

const LIFETIME: Duration = Duration::from_secs(120);
const KEY_FILE: &str = "authenticator.key";
const MAX_KEYS: usize = 8;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Factors {
    handle: Uuid,
    pub(crate) generation: Uuid,
    otp: Option<Authenticator>,
    keys: Vec<NamedKey>,
}
impl Default for Factors {
    fn default() -> Self {
        Self {
            handle: Uuid::new_v4(),
            generation: Uuid::new_v4(),
            otp: None,
            keys: vec![],
        }
    }
}
#[derive(Serialize, Deserialize)]
struct NamedKey {
    id: Uuid,
    label: String,
    key: Passkey,
    counter: u32,
}
#[derive(Serialize, Deserialize)]
struct Authenticator {
    id: Uuid,
    nonce: [u8; 12],
    sealed: Vec<u8>,
    last_step: u64,
}
#[derive(Clone, PartialEq, Eq)]
pub(crate) enum Subject {
    Owner([u8; 32]),
    Team(String, i64),
}
#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Verify {
    Passkey { username: String },
    Finish { challenge: Uuid, proof: Proof },
    Enroll { ticket: Uuid, action: Manage },
    Google,
}
#[derive(Deserialize)]
#[serde(
    tag = "method",
    content = "value",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub(crate) enum Proof {
    Totp(String),
    Passkey(Box<PublicKeyCredential>),
    Register(Box<RegisterPublicKeyCredential>),
}
#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Manage {
    Status,
    StartTotp,
    StartPasskey { label: String },
    Confirm { challenge: Uuid, proof: Proof },
    Remove { id: Uuid },
}

pub(crate) enum Start {
    PasskeyOnly,
    Primary,
    Google,
}

enum Ceremony {
    Setup {
        google: bool,
        started: bool,
    },
    Login {
        totp: bool,
        state: Option<PasskeyAuthentication>,
        google_options: Option<Value>,
    },
    Enroll {
        session: [u8; 32],
        handle: Uuid,
        form: Enrollment,
    },
}
enum Enrollment {
    Totp(Authenticator),
    Passkey(String, PasskeyRegistration),
}
struct Pending {
    created: Instant,
    subject: Subject,
    ceremony: Ceremony,
}
pub(crate) struct Attempt {
    pub subject: Subject,
    state: Option<PasskeyAuthentication>,
    totp: bool,
    proof: Proof,
}

pub(crate) struct Engine {
    root: PathBuf,
    rp: Option<Webauthn>,
    pending: Mutex<HashMap<Uuid, Pending>>,
}
fn random<const N: usize>() -> Result<[u8; N]> {
    let mut buf = [0; N];
    SystemRandom::new()
        .fill(&mut buf)
        .map_err(|_| Error::Unavailable)?;
    Ok(buf)
}
fn clock() -> Result<u64> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| Error::Unavailable)?
        .as_secs())
}

fn totp(seed: &[u8], username: &str) -> Result<totp_rs::Totp> {
    totp_rs::Builder::new()
        .with_secret(seed)
        .with_issuer(Some("Soulsteads"))
        .with_account_name(username)
        .with_algorithm(totp_rs::Algorithm::SHA1)
        .with_digits(6)
        .with_step_duration(30)
        .with_skew(1)
        .build()
        .map_err(|_| Error::Unavailable)
}

impl Engine {
    pub fn new(root: &Path, origin: &url::Url) -> Self {
        let rp = origin
            .domain()
            .filter(|_| origin.scheme() == "https")
            .and_then(|host| {
                WebauthnBuilder::new(host, origin)
                    .ok()?
                    .rp_name("Soulsteads Agent Manager")
                    .build()
                    .ok()
            });
        Self {
            root: root.to_owned(),
            rp,
            pending: Default::default(),
        }
    }
    pub fn supported(&self) -> bool {
        self.rp.is_some()
    }

    // A database snapshot alone must not contain usable authenticator seeds.
    // Never replace a missing key while validating an existing enrollment.
    fn key(&self, create: bool) -> Result<aead::LessSafeKey> {
        let read = || -> anyhow::Result<[u8; 32]> {
            crate::owner::private_root(&self.root)?;
            if create && crate::owner::open_private(&self.root, KEY_FILE)?.is_none() {
                let mut tmp = tempfile::NamedTempFile::new_in(&self.root)?;
                tmp.write_all(
                    &random::<32>().map_err(|_| anyhow::anyhow!("randomness unavailable"))?,
                )?;
                tmp.as_file().sync_all()?;
                if let Err(e) = tmp.persist_noclobber(self.root.join(KEY_FILE))
                    && e.error.kind() != std::io::ErrorKind::AlreadyExists
                {
                    return Err(e.into());
                }
                std::fs::File::open(&self.root)?.sync_all()?;
            }
            let mut file = crate::owner::open_private(&self.root, KEY_FILE)?
                .ok_or_else(|| anyhow::anyhow!("missing authenticator key"))?;
            anyhow::ensure!(file.metadata()?.len() == 32);
            let mut buf = [0; 32];
            file.read_exact(&mut buf)?;
            Ok(buf)
        };
        let key = read().map_err(|_| Error::Unavailable)?;
        Ok(aead::LessSafeKey::new(
            aead::UnboundKey::new(&aead::AES_256_GCM, &key).map_err(|_| Error::Unavailable)?,
        ))
    }

    fn save(&self, subject: Subject, ceremony: Ceremony) -> Result<Uuid> {
        let mut pending = self.pending.lock().map_err(|_| Error::Unavailable)?;
        pending.retain(|_, item| item.created.elapsed() < LIFETIME);
        if pending.len() >= 512 {
            return Err(Error::Busy);
        }
        let challenge = Uuid::new_v4();
        pending.insert(
            challenge,
            Pending {
                created: Instant::now(),
                subject,
                ceremony,
            },
        );
        Ok(challenge)
    }
    fn take(&self, challenge: Uuid) -> Result<Pending> {
        self.pending
            .lock()
            .map_err(|_| Error::Unavailable)?
            .remove(&challenge)
            .filter(|p| p.created.elapsed() < LIFETIME)
            .ok_or(Error::Denied)
    }
    pub fn start(&self, subject: Subject, record: &Factors, start: Start) -> Result<Value> {
        let totp = !matches!(start, Start::PasskeyOnly) && record.otp.is_some();
        let (options, state) = match (&self.rp, record.keys.is_empty()) {
            (Some(rp), false) => {
                let keys: Vec<_> = record.keys.iter().map(|k| k.key.clone()).collect();
                let (opts, state) = rp
                    .start_passkey_authentication(&keys)
                    .map_err(|_| Error::Unavailable)?;
                (json!(opts), Some(state))
            }
            _ if totp => (Value::Null, None),
            _ => return Err(Error::Denied),
        };
        let google_options = matches!(start, Start::Google).then(|| options.clone());
        let challenge = self.save(
            subject,
            Ceremony::Login {
                totp,
                state,
                google_options,
            },
        )?;
        Ok(json!({"challenge":challenge,"totp":totp,"options":options}))
    }
    // This ticket is never a credential for Manager or for a managed app.
    pub fn require_setup(&self, subject: Subject, google: bool) -> Result<Value> {
        let ticket = self.save(
            subject,
            Ceremony::Setup {
                google,
                started: false,
            },
        )?;
        Ok(json!({"challenge":ticket,"enroll":true,"webauthn":self.supported()}))
    }
    pub fn setup_subject(&self, ticket: Uuid) -> Result<Subject> {
        let pending = self.pending.lock().map_err(|_| Error::Unavailable)?;
        let item = pending
            .get(&ticket)
            .filter(|p| {
                p.created.elapsed() < LIFETIME && matches!(p.ceremony, Ceremony::Setup { .. })
            })
            .ok_or(Error::Denied)?;
        Ok(item.subject.clone())
    }
    pub fn setup_only(
        &self,
        ticket: Uuid,
        subject: Subject,
        record: &mut Factors,
        username: &str,
        action: Manage,
    ) -> Result<(Value, Option<&'static str>)> {
        use sha2::{Digest, Sha256};
        if record.enabled() {
            return Err(Error::Denied);
        }
        {
            let mut pending = self.pending.lock().map_err(|_| Error::Unavailable)?;
            let item = pending
                .get_mut(&ticket)
                .filter(|p| p.subject == subject && p.created.elapsed() < LIFETIME)
                .ok_or(Error::Denied)?;
            let Ceremony::Setup { started, .. } = &mut item.ceremony else {
                return Err(Error::Denied);
            };
            match &action {
                Manage::StartTotp | Manage::StartPasskey { .. } if !*started => *started = true,
                Manage::Confirm { .. } if *started => {
                    pending.remove(&ticket);
                }
                _ => return Err(Error::Denied),
            }
        }
        self.manage(
            record,
            subject,
            username,
            Sha256::digest(ticket.as_bytes()).into(),
            action,
        )
    }
    pub fn manage_protected(
        &self,
        required: bool,
        record: &mut Factors,
        subject: Subject,
        username: &str,
        session: [u8; 32],
        action: Manage,
    ) -> Result<(Value, Option<&'static str>)> {
        if required
            && matches!(action, Manage::Remove { .. })
            && record.keys.len() + usize::from(record.otp.is_some()) <= 1
        {
            return Err(Error::Conflict);
        }
        let status = matches!(action, Manage::Status);
        let (mut response, changed) = self.manage(record, subject, username, session, action)?;
        if status {
            response["required"] = json!(required);
        }
        Ok((response, changed))
    }
    pub fn resume_google(&self, challenge: Uuid) -> Result<Value> {
        let mut pending = self.pending.lock().map_err(|_| Error::Unavailable)?;
        let item = pending
            .get_mut(&challenge)
            .filter(|p| p.created.elapsed() < LIFETIME && matches!(p.subject, Subject::Team(..)))
            .ok_or(Error::Denied)?;
        match &mut item.ceremony {
            Ceremony::Setup { google, .. } if *google => {
                *google = false;
                Ok(json!({"challenge":challenge,"enroll":true,"webauthn":self.supported()}))
            }
            Ceremony::Login {
                totp,
                google_options,
                ..
            } => {
                let options = google_options.take().ok_or(Error::Denied)?;
                Ok(json!({"challenge":challenge,"totp":totp,"options":options}))
            }
            _ => Err(Error::Denied),
        }
    }
    pub fn attempt(&self, challenge: Uuid, proof: Proof) -> Result<Attempt> {
        let pending = self.take(challenge)?;
        let Ceremony::Login { state, totp, .. } = pending.ceremony else {
            return Err(Error::Denied);
        };
        Ok(Attempt {
            subject: pending.subject,
            state,
            totp,
            proof,
        })
    }
    pub fn verify(&self, record: &mut Factors, attempt: Attempt) -> Result<()> {
        match attempt.proof {
            Proof::Totp(code) if attempt.totp => self.accept(
                record.handle,
                record.otp.as_mut().ok_or(Error::Denied)?,
                &code,
            ),
            Proof::Passkey(response) => {
                if response
                    .get_user_unique_id()
                    .is_some_and(|id| id != record.handle.as_bytes())
                {
                    return Err(Error::Denied);
                }
                let result = self
                    .rp
                    .as_ref()
                    .ok_or(Error::Denied)?
                    .finish_passkey_authentication(&response, &attempt.state.ok_or(Error::Denied)?)
                    .map_err(|_| Error::Denied)?;
                let key = record
                    .keys
                    .iter_mut()
                    .find(|k| k.key.cred_id() == result.cred_id())
                    .ok_or(Error::Denied)?;
                let next = result.counter();
                if !result.user_verified() || (key.counter != 0 && next <= key.counter) {
                    return Err(Error::Denied);
                }
                key.key.update_credential(&result).ok_or(Error::Denied)?;
                key.counter = next;
                Ok(())
            }
            _ => Err(Error::Denied),
        }
    }
    fn accept(&self, handle: Uuid, auth: &mut Authenticator, code: &str) -> Result<()> {
        if code.len() != 6 || !code.bytes().all(|c| c.is_ascii_digit()) {
            return Err(Error::Denied);
        }
        let mut sealed = auth.sealed.clone();
        let raw = self
            .key(false)?
            .open_in_place(
                aead::Nonce::assume_unique_for_key(auth.nonce),
                aead::Aad::from(handle.as_bytes()),
                &mut sealed,
            )
            .map_err(|_| Error::Unavailable)?;
        let step = totp(raw, "account")?
            .check(code, clock()?)
            .filter(|n| *n > auth.last_step)
            .ok_or(Error::Denied)?;
        auth.last_step = step;
        Ok(())
    }
    pub fn manage(
        &self,
        record: &mut Factors,
        subject: Subject,
        username: &str,
        session: [u8; 32],
        request: Manage,
    ) -> Result<(Value, Option<&'static str>)> {
        let enroll = |form: Enrollment| {
            self.save(
                subject.clone(),
                Ceremony::Enroll {
                    session,
                    handle: record.handle,
                    form,
                },
            )
        };
        let event = match request {
            Manage::Status => {
                let passkeys: Vec<_> = record
                    .keys
                    .iter()
                    .map(|k| json!({"id":k.id, "label":k.label}))
                    .collect();
                let response = json!({
                    "totp":record.otp.as_ref().map(|a|a.id),
                    "passkeys":passkeys,
                    "webauthn":self.supported()
                });
                return Ok((response, None));
            }
            Manage::StartTotp => {
                if record.otp.is_some() {
                    return Err(Error::Conflict);
                }
                let mut seed = random::<20>()?.to_vec();
                let otp = totp(&seed, username)?;
                let uri = otp.to_url().map_err(|_| Error::Unavailable)?;
                let qr = qrcode::QrCode::new(uri.as_bytes()).map_err(|_| Error::Unavailable)?;
                let pixels: String = qr
                    .to_colors()
                    .iter()
                    .map(|c| if *c == qrcode::Color::Dark { '1' } else { '0' })
                    .collect();
                let nonce = random()?;
                self.key(true)?
                    .seal_in_place_append_tag(
                        aead::Nonce::assume_unique_for_key(nonce),
                        aead::Aad::from(record.handle.as_bytes()),
                        &mut seed,
                    )
                    .map_err(|_| Error::Unavailable)?;
                let challenge = enroll(Enrollment::Totp(Authenticator {
                    id: Uuid::new_v4(),
                    nonce,
                    sealed: seed,
                    last_step: 0,
                }))?;
                return Ok((
                    json!({"challenge":challenge,"secret":otp.secret().to_base32(),"pixels":pixels,"width":qr.width()}),
                    None,
                ));
            }
            Manage::StartPasskey { label } => {
                let label = label.trim();
                if label.is_empty()
                    || label.len() > 64
                    || label.chars().any(char::is_control)
                    || record.keys.len() >= MAX_KEYS
                {
                    return Err(Error::Invalid);
                }
                let ids = record
                    .keys
                    .iter()
                    .map(|k| k.key.cred_id().clone())
                    .collect();
                let (options, state) = self
                    .rp
                    .as_ref()
                    .ok_or(Error::Invalid)?
                    .start_passkey_registration(record.handle, username, username, Some(ids))
                    .map_err(|_| Error::Invalid)?;
                let challenge = enroll(Enrollment::Passkey(label.to_owned(), state))?;
                return Ok((json!({"challenge":challenge,"options":options}), None));
            }
            Manage::Confirm { challenge, proof } => {
                let p = self.take(challenge)?;
                let Ceremony::Enroll {
                    session: expected,
                    handle,
                    form,
                } = p.ceremony
                else {
                    return Err(Error::Denied);
                };
                if p.subject != subject || expected != session {
                    return Err(Error::Denied);
                }
                // The first registration allocates the handle before it is saved.
                if record.enabled() && record.handle != handle {
                    return Err(Error::Denied);
                }
                record.handle = handle;
                match (form, proof) {
                    (Enrollment::Totp(mut auth), Proof::Totp(code)) if record.otp.is_none() => {
                        self.accept(handle, &mut auth, &code)?;
                        record.otp = Some(auth);
                        "totp_added"
                    }
                    (Enrollment::Passkey(label, state), Proof::Register(response))
                        if record.keys.len() < MAX_KEYS =>
                    {
                        let key = self
                            .rp
                            .as_ref()
                            .ok_or(Error::Denied)?
                            .finish_passkey_registration(&response, &state)
                            .map_err(|_| Error::Denied)?;
                        if record.keys.iter().any(|k| k.key.cred_id() == key.cred_id()) {
                            return Err(Error::Conflict);
                        }
                        record.keys.push(NamedKey {
                            id: Uuid::new_v4(),
                            label,
                            key,
                            counter: 0,
                        });
                        "passkey_added"
                    }
                    _ => return Err(Error::Denied),
                }
            }
            Manage::Remove { id } => {
                if record.otp.as_ref().is_some_and(|a| a.id == id) {
                    record.otp = None;
                    "totp_removed"
                } else {
                    let index = record
                        .keys
                        .iter()
                        .position(|key| key.id == id)
                        .ok_or(Error::Invalid)?;
                    record.keys.remove(index);
                    "passkey_removed"
                }
            }
        };
        record.generation = Uuid::new_v4();
        Ok((json!({"changed":true}), Some(event)))
    }
}

impl Factors {
    pub fn summary(&self) -> Value {
        json!({"totp":self.otp.is_some(),"passkeys":self.keys.len()})
    }
    pub fn enabled(&self) -> bool {
        self.otp.is_some() || !self.keys.is_empty()
    }
    pub fn credential_ids(&self) -> impl Iterator<Item = &[u8]> {
        self.keys.iter().map(|key| key.key.cred_id().as_ref())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> (tempfile::TempDir, Engine) {
        let root = crate::owner::private_test_directory().unwrap();
        let engine = Engine::new(
            root.path(),
            &url::Url::parse("http://127.0.0.1:7810").unwrap(),
        );
        (root, engine)
    }

    fn owner() -> Subject {
        Subject::Owner([7; 32])
    }

    fn enrollment(engine: &Engine, record: &mut Factors) -> (Uuid, String) {
        let (setup, event) = engine
            .manage(record, owner(), "alice", [1; 32], Manage::StartTotp)
            .unwrap();
        assert!(event.is_none());
        let secret = totp_rs::Secret::try_from_base32(setup["secret"].as_str().unwrap()).unwrap();
        let code = totp(secret.as_bytes(), "alice")
            .unwrap()
            .generate(clock().unwrap())
            .to_string();
        (
            serde_json::from_value(setup["challenge"].clone()).unwrap(),
            code,
        )
    }

    #[test]
    fn confirmation_requires_current_account_and_enrolling_session() {
        let (_root, engine) = setup();
        let mut record = Factors::default();
        for (subject, session) in [
            (owner(), [2; 32]),
            (Subject::Owner([0; 32]), [1; 32]),
            (Subject::Team("alice".into(), 1), [1; 32]),
        ] {
            let (challenge, code) = enrollment(&engine, &mut record);
            let confirm = || Manage::Confirm {
                challenge,
                proof: Proof::Totp(code.clone()),
            };
            assert!(matches!(
                engine.manage(&mut record, subject, "alice", session, confirm()),
                Err(Error::Denied)
            ));
            assert!(matches!(
                engine.manage(&mut record, owner(), "alice", [1; 32], confirm()),
                Err(Error::Denied)
            ));
            assert!(!record.enabled());
        }
    }

    #[test]
    fn expiration_and_wrong_proof_do_not_enable_a_method() {
        let (_root, engine) = setup();
        let mut record = Factors::default();
        let (challenge, code) = enrollment(&engine, &mut record);
        engine
            .pending
            .lock()
            .unwrap()
            .get_mut(&challenge)
            .unwrap()
            .created -= LIFETIME;
        let confirm = Manage::Confirm {
            challenge,
            proof: Proof::Totp(code),
        };
        assert!(matches!(
            engine.manage(&mut record, owner(), "alice", [1; 32], confirm),
            Err(Error::Denied)
        ));
        let (challenge, _) = enrollment(&engine, &mut record);
        let confirm = Manage::Confirm {
            challenge,
            proof: Proof::Totp("00000".into()),
        };
        assert!(matches!(
            engine.manage(&mut record, owner(), "alice", [1; 32], confirm),
            Err(Error::Denied)
        ));
        assert!(!record.enabled());
        assert!(!engine.supported());
        assert!(
            engine
                .manage(
                    &mut record,
                    owner(),
                    "alice",
                    [1; 32],
                    Manage::StartPasskey {
                        label: "test".into()
                    }
                )
                .is_err()
        );
    }

    #[test]
    fn authenticator_requires_primary_proof_and_original_private_key() {
        let (root, engine) = setup();
        let mut record = Factors::default();
        let generation = record.generation;
        let (challenge, code) = enrollment(&engine, &mut record);
        let confirm = Manage::Confirm {
            challenge,
            proof: Proof::Totp(code.clone()),
        };
        let (_, event) = engine
            .manage(&mut record, owner(), "alice", [1; 32], confirm)
            .unwrap();
        assert_eq!(event, Some("totp_added"));
        assert_ne!(generation, record.generation);
        let (status, _) = engine
            .manage(&mut record, owner(), "alice", [1; 32], Manage::Status)
            .unwrap();
        assert_eq!(
            status,
            json!({"totp":record.otp.as_ref().unwrap().id,"passkeys":[],"webauthn":false})
        );
        assert!(matches!(
            engine.start(owner(), &record, Start::PasskeyOnly),
            Err(Error::Denied)
        ));
        let login = engine.start(owner(), &record, Start::Primary).unwrap();
        let id = serde_json::from_value(login["challenge"].clone()).unwrap();
        assert!(engine.resume_google(id).is_err());
        let attempt = engine.attempt(id, Proof::Totp(code.clone())).unwrap();
        assert!(matches!(
            engine.verify(&mut record, attempt),
            Err(Error::Denied)
        ));
        let auth = record.otp.as_mut().unwrap();
        assert!(matches!(
            engine.accept(Uuid::new_v4(), auth, &code),
            Err(Error::Unavailable)
        ));
        std::fs::remove_file(root.path().join(KEY_FILE)).unwrap();
        assert!(matches!(
            engine.accept(record.handle, auth, &code),
            Err(Error::Unavailable)
        ));
        assert!(!root.path().join(KEY_FILE).exists());
    }

    #[test]
    fn google_continuation_expires_after_one_attempt() {
        let (_root, engine) = setup();
        let id = engine
            .save(
                Subject::Team("alice".into(), 1),
                Ceremony::Login {
                    totp: true,
                    state: None,
                    google_options: Some(Value::Null),
                },
            )
            .unwrap();
        let response = engine.resume_google(id).unwrap();
        assert_eq!(response, json!({"challenge":id,"totp":true,"options":null}));
        assert!(engine.resume_google(id).is_err());
        assert!(engine.attempt(id, Proof::Totp("unused".into())).is_ok());
        assert!(engine.resume_google(id).is_err());
    }
}
