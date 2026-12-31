//! Google OpenID Connect for explicitly provisioned team accounts.
//! Only fixed Google endpoints are used. The browser never supplies an ID token.
use super::{Error, Result, Service};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode, decode_header};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    sync::Mutex,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;

pub(crate) const CALLBACK: &str = "/auth/google/callback";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Google {
    client_id: String,
    client_secret: String,
    hosted_domain: Option<String>,
}
pub(super) fn domain(value: &str) -> bool {
    value.len() <= 253
        && value.contains('.')
        && value.split('.').all(|label| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
}
pub(super) fn valid_subject(value: &str) -> bool {
    (1..=255).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b))
}

impl Google {
    pub fn validate(&self) -> Result<()> {
        if !self.client_id.ends_with(".apps.googleusercontent.com")
            || !valid_subject(&self.client_id)
            || !(16..=512).contains(&self.client_secret.len())
            || self.hosted_domain.as_deref().is_some_and(|s| !domain(s))
        {
            return Err(Error::Invalid);
        }
        Ok(())
    }
    pub fn identity(&self) -> (&str, Option<&str>) {
        (&self.client_id, self.hosted_domain.as_deref())
    }
}
pub(super) struct Flow {
    expires: Instant,
    verifier: String,
    state: String,
    nonce: String,
    destination: String,
}
pub(super) type Flows = Mutex<HashMap<String, Flow>>;
fn random() -> String {
    format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}

#[derive(Deserialize)]
struct Claims {
    sub: String,
    nonce: String,
    azp: Option<String>,
    hd: Option<String>,
    iat: u64,
    aud: String,
}
#[derive(Deserialize)]
struct Keys {
    keys: Vec<Key>,
}
#[derive(Deserialize)]
struct Key {
    kid: String,
    kty: String,
    alg: String,
    #[serde(rename = "use")]
    usage: String,
    n: String,
    e: String,
}

impl Google {
    fn verify(&self, id_token: &str, keys: Keys, nonce: &str) -> Result<String> {
        let header = decode_header(id_token).map_err(|_| Error::Denied)?;
        if header.alg != Algorithm::RS256 {
            return Err(Error::Denied);
        }
        let kid = header.kid.ok_or(Error::Denied)?;
        let key = keys
            .keys
            .iter()
            .find(|k| k.kid == kid && k.kty == "RSA" && k.alg == "RS256" && k.usage == "sig")
            .ok_or(Error::Denied)?;
        let key = DecodingKey::from_rsa_components(&key.n, &key.e).map_err(|_| Error::Denied)?;
        let mut validation = Validation::new(Algorithm::RS256);
        validation.set_audience(&[&self.client_id]);
        validation.set_issuer(&["https://accounts.google.com", "accounts.google.com"]);
        validation.set_required_spec_claims(&["iss", "sub", "aud", "exp"]);
        validation.leeway = 0;
        validation.validate_nbf = true;
        let c = decode::<Claims>(id_token, &key, &validation)
            .map_err(|_| Error::Denied)?
            .claims;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| Error::Unavailable)?
            .as_secs();
        if c.nonce != nonce
            || c.aud != self.client_id
            || c.azp.is_some_and(|p| p != self.client_id)
            || !valid_subject(&c.sub)
            || c.iat > now + 60
            || c.iat.saturating_add(360) < now
            || self
                .hosted_domain
                .as_ref()
                .is_some_and(|d| Some(d) != c.hd.as_ref())
        {
            return Err(Error::Denied);
        }
        Ok(c.sub)
    }
}
async fn json<T: serde::de::DeserializeOwned>(req: reqwest::RequestBuilder) -> Result<T> {
    let mut res = req.send().await.map_err(|_| Error::Unavailable)?;
    if res.status() != reqwest::StatusCode::OK {
        return Err(Error::Denied);
    }
    let mut body = Vec::new();
    while let Some(chunk) = res.chunk().await.map_err(|_| Error::Unavailable)? {
        if body.len() + chunk.len() > 65536 {
            return Err(Error::Unavailable);
        }
        body.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&body).map_err(|_| Error::Unavailable)
}
impl Service {
    pub(crate) fn start_google(
        &self,
        origin: &str,
        query: Option<&str>,
    ) -> Result<(String, String)> {
        let google = self.cfg.google.as_ref().ok_or(Error::Denied)?;
        let destination = match query {
            Some(q) if q.len() <= 4096 && q.is_ascii() => format!("/team?{q}"),
            None => "/team".into(),
            _ => return Err(Error::Invalid),
        };
        let verifier = random();
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        let state = random();
        let nonce = random();
        let id = random();
        let mut url = url::Url::parse("https://accounts.google.com/o/oauth2/v2/auth")
            .map_err(|_| Error::Unavailable)?;
        url.query_pairs_mut().extend_pairs([
            ("client_id", google.client_id.as_str()),
            ("redirect_uri", &format!("{origin}{CALLBACK}")),
            ("scope", "openid"),
            ("response_type", "code"),
            ("state", &state),
            ("nonce", &nonce),
            ("code_challenge", &challenge),
            ("code_challenge_method", "S256"),
            ("prompt", "select_account"),
        ]);
        if let Some(domain) = &google.hosted_domain {
            url.query_pairs_mut().append_pair("hd", domain);
        }
        let now = Instant::now();
        let mut flows = self.flows.lock().map_err(|_| Error::Unavailable)?;
        flows.retain(|_, f| f.expires > now);
        if flows.len() >= 256 {
            return Err(Error::Busy);
        }
        flows.insert(
            id.clone(),
            Flow {
                state,
                nonce,
                verifier,
                destination,
                expires: now + Duration::from_secs(300),
            },
        );
        Ok((id, url.to_string()))
    }

    pub(crate) async fn finish_google(
        &self,
        engine: &super::factors::Engine,
        origin: &str,
        id: &str,
        query: &str,
    ) -> Result<(String, serde_json::Value)> {
        #[derive(Deserialize)]
        struct Token {
            id_token: String,
        }
        let google = self.cfg.google.as_ref().ok_or(Error::Denied)?;
        let flow = self
            .flows
            .lock()
            .map_err(|_| Error::Unavailable)?
            .remove(id)
            .ok_or(Error::Denied)?;
        let (mut state, mut code) = (None, None);
        for (k, v) in url::form_urlencoded::parse(query.as_bytes()) {
            match k.as_ref() {
                "state" if state.is_none() => state = Some(v),
                "code" if code.is_none() => code = Some(v),
                "state" | "code" | "error" => return Err(Error::Denied),
                _ => (),
            }
        }
        let code = code
            .filter(|s| !s.is_empty() && s.len() <= 2048)
            .ok_or(Error::Denied)?;
        if state.as_deref() != Some(&flow.state) || flow.expires <= Instant::now() {
            return Err(Error::Denied);
        }
        let _permit = self.auth.try_acquire().map_err(|_| Error::Busy)?;
        let client = reqwest::Client::builder()
            .https_only(true)
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(6))
            .build()
            .map_err(|_| Error::Unavailable)?;
        let token: Token = json(client.post("https://oauth2.googleapis.com/token").form(&[
            ("client_id", google.client_id.as_str()),
            ("client_secret", &google.client_secret),
            ("code", &code),
            ("code_verifier", &flow.verifier),
            ("grant_type", "authorization_code"),
            ("redirect_uri", &format!("{origin}{CALLBACK}")),
        ]))
        .await?;
        let keys = json(client.get("https://www.googleapis.com/oauth2/v3/certs")).await?;
        let subject = google.verify(&token.id_token, keys, &flow.nonce)?;
        let result = self.google_session(engine, &subject).await?;
        Ok((flow.destination, result))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    // The test issuer signs a fresh set of independent OIDC responses. No user
    // credentials, static private keys or external requests are involved.
    #[test]
    fn workspace_members_require_an_active_direct_user() {
        let page: GroupPage = serde_json::from_value(serde_json::json!({"members":[
            {"id":"123","type":"USER","status":"ACTIVE"},
            {"id":"124","type":"USER","status":"SUSPENDED"},
            {"id":"125","type":"GROUP","status":"ACTIVE"},
            {"id":"126","type":"USER"},
            {"id":"alias@example.org","type":"USER","status":"ACTIVE"}
        ], "nextPageToken":"next"}))
        .unwrap();
        assert_eq!(page.next.as_deref(), Some("next"));
        assert_eq!(
            page.members
                .into_iter()
                .filter(GroupMember::active_user)
                .map(|m| m.id)
                .collect::<Vec<_>>(),
            ["123"]
        );
    }

    #[test]
    fn verify_google_claims_and_key_binding() {
        let output = std::process::Command::new("node")
            .arg("-e")
            .arg(
                r#"
        const {generateKeyPairSync,sign}=require('node:crypto');
        const {publicKey,privateKey}=generateKeyPairSync('rsa',{modulusLength:2048});
        const key={...publicKey.export({format:'jwk'}),alg:'RS256',kid:'test',use:'sig'};
        const encode=v=>Buffer.from(JSON.stringify(v)).toString('base64url');
        const now=Math.floor(Date.now()/1000);
        const issue=patch=>{
            const payload={iss:'https://accounts.google.com',aud:'test.apps.googleusercontent.com',
                iat:now,exp:now+300,sub:'10000001',nonce:'unique',hd:'example.test',...patch};
            const input=encode({alg:'RS256',kid:key.kid})+'.'+encode(payload);
            return input+'.'+sign('sha256', Buffer.from(input), privateKey).toString('base64url');
        };
        console.log(JSON.stringify({keys:[key],valid:issue({}),invalid:[
            {aud:'different'}, {iss:'other'}, {exp:now-60}, {iat:now+300},
            {hd:'other.test'}, {azp:'other'}, {nonce:'other'}, {sub:''}
        ].map(issue)}));
        "#,
            )
            .output()
            .expect("Node.js for the local Google identity fixture");
        assert!(output.status.success());
        let fixture: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        let keys = || serde_json::from_value(fixture.clone()).unwrap();
        let google = Google {
            client_id: "test.apps.googleusercontent.com".into(),
            client_secret: random(),
            hosted_domain: Some("example.test".into()),
        };
        google.validate().unwrap();
        let valid = fixture["valid"].as_str().unwrap();
        assert_eq!(google.verify(valid, keys(), "unique").unwrap(), "10000001");
        for invalid in fixture["invalid"].as_array().unwrap() {
            assert!(
                google
                    .verify(invalid.as_str().unwrap(), keys(), "unique")
                    .is_err()
            );
        }
        assert!(
            google
                .verify(valid, Keys { keys: vec![] }, "unique")
                .is_err()
        );
    }
}

#[derive(Deserialize)]
struct GroupPage {
    #[serde(default)]
    members: Vec<GroupMember>,
    #[serde(rename = "nextPageToken")]
    next: Option<String>,
}
#[derive(Deserialize)]
struct GroupMember {
    id: String,
    #[serde(rename = "type")]
    kind: String,
    status: Option<String>,
}

impl GroupMember {
    fn active_user(&self) -> bool {
        self.kind == "USER" && self.status.as_deref() == Some("ACTIVE") && valid_subject(&self.id)
    }
}

impl Google {
    // Workspace Directory API with a separate offline, read-only permission.
    // The OIDC login and the group membership both use the immutable user ID.
    pub(super) async fn members(
        &self,
        refresh: &str,
        group: &str,
    ) -> Result<std::collections::HashSet<String>> {
        #[derive(Deserialize)]
        struct Access {
            access_token: String,
        }
        let client = reqwest::Client::builder()
            .https_only(true)
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(5))
            .build()
            .map_err(|_| Error::Unavailable)?;
        let token: Access = json(client.post("https://oauth2.googleapis.com/token").form(&[
            ("client_id", self.client_id.as_str()),
            ("client_secret", self.client_secret.as_str()),
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh),
        ]))
        .await?;
        let url = format!("https://admin.googleapis.com/admin/directory/v1/groups/{group}/members");
        let mut ids = std::collections::HashSet::new();
        let mut page = None;
        for _ in 0..50 {
            let mut req = client.get(&url).bearer_auth(&token.access_token).query(&[
                ("maxResults", "100"),
                ("fields", "nextPageToken,members(id,type,status)"),
            ]);
            if let Some(key) = page {
                req = req.query(&[("pageToken", key)]);
            }
            let result: GroupPage = json(req).await?;
            ids.extend(
                result
                    .members
                    .into_iter()
                    .filter(GroupMember::active_user)
                    .map(|m| m.id),
            );
            page = result.next;
            if page.is_none() {
                return Ok(ids);
            }
        }
        Err(Error::Unavailable)
    }
}
