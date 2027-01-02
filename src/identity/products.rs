//! Confidential managed web applications. A product gets a separate opaque
//! credential and can resolve only its own signed-in subject and team.
use super::{Binding, Error, Result, Role, Service, service::digest};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use uuid::Uuid;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Application {
    pub client_id: String,
    pub redirect_uri: String,
    secret_sha256: String,
    #[serde(default)]
    pub roles: std::collections::BTreeMap<String, bool>,
    #[serde(default)]
    pub workloads: bool,
}

impl Application {
    pub fn valid(&self) -> bool {
        let Ok(url) = url::Url::parse(&self.redirect_uri) else {
            return false;
        };
        self.roles.len() <= 64
            && self.roles.keys().all(|k| super::name(k))
            && super::name(&self.client_id)
            && crate::transport::valid_revision(&self.secret_sha256)
            && url.scheme() == "https"
            && url.host().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none()
            && url.as_str() == self.redirect_uri
            && self.redirect_uri.len() <= 1024
    }
    pub fn accepts_role(&self, role: Option<&str>) -> bool {
        match role {
            Some(key) => self.roles.contains_key(key),
            None => self.roles.is_empty(),
        }
    }
    pub fn scope(&self) -> String {
        format!("app:{}", self.client_id)
    }
    pub fn policy(&self) -> String {
        format!(
            "{:x}",
            Sha256::digest(format!(
                "{}\0{}\0{}",
                self.client_id, self.redirect_uri, self.secret_sha256
            ))
        )
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Authorization {
    pub client_id: String,
    redirect_uri: String,
    response_type: String,
    code_challenge_method: String,
    code_challenge: String,
    state: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Exchange {
    client_id: String,
    client_secret: String,
    grant_type: String,
    code: String,
    redirect_uri: String,
    code_verifier: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TokenRequest {
    client_id: String,
    client_secret: String,
    token: String,
    role_protocol: Option<String>,
}

fn opaque() -> String {
    format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}
fn hash(value: &str) -> Vec<u8> {
    Sha256::digest(value.as_bytes()).to_vec()
}
fn unreserved(value: &str) -> bool {
    value
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"-._~".contains(&b))
}

impl Service {
    pub(super) fn application(&self, id: &str) -> Result<&Application> {
        self.cfg
            .applications
            .iter()
            .find(|a| a.client_id == id)
            .ok_or(Error::Denied)
    }
    pub(super) fn authenticate(&self, id: &str, secret: &str) -> Result<&Application> {
        let app = self.application(id)?;
        let actual = format!("{:x}", Sha256::digest(secret.as_bytes()));
        if !(32..=512).contains(&secret.len())
            || !bool::from(actual.as_bytes().ct_eq(app.secret_sha256.as_bytes()))
        {
            return Err(Error::Denied);
        }
        Ok(app)
    }
    pub fn application_origin(&self, g: &Binding) -> Option<String> {
        let app = self.application(g.scope.strip_prefix("app:")?).ok()?;
        if g.role != Role::Member
            || g.policy != app.policy()
            || !app.accepts_role(g.product_role.as_deref())
        {
            return None;
        }
        Some(
            url::Url::parse(&app.redirect_uri)
                .ok()?
                .origin()
                .ascii_serialization(),
        )
    }
    pub async fn authorize(
        &self,
        token: &str,
        g: &Binding,
        request: Authorization,
    ) -> Result<Value> {
        let app = self.application(&request.client_id)?;
        if g.scope != app.scope()
            || g.role != Role::Member
            || g.policy != app.policy()
            || !app.accepts_role(g.product_role.as_deref())
            || request.response_type != "code"
            || request.redirect_uri != app.redirect_uri
            || request.code_challenge_method != "S256"
            || !URL_SAFE_NO_PAD
                .decode(&request.code_challenge)
                .is_ok_and(|v| v.len() == 32)
            || !(22..=256).contains(&request.state.len())
            || !unreserved(&request.state)
        {
            return Err(Error::Invalid);
        }
        let (_permit, mut db) = self.client().await?;
        let tx = db.transaction().await?;
        let code = opaque();
        tx.execute(
            "DELETE FROM product_access WHERE expires_at<=clock_timestamp()",
            &[],
        )
        .await?;
        let rows=tx.execute("INSERT INTO product_access(digest,session_digest,binding,challenge,expires_at)
            SELECT $1,s.digest,$2,$3,clock_timestamp()+interval '60 seconds' FROM sessions s
            WHERE s.digest=$4 AND s.account=$5 AND s.audience=$6 AND s.provider_tag=$7 AND s.expires_at>clock_timestamp()",
            &[&hash(&code),&g.id,&request.code_challenge,&digest(token)?,&g.account,&self.cfg.audience,&self.session_tag()?]).await?;
        if rows != 1 {
            return Err(Error::Denied);
        }
        tx.execute(
            "INSERT INTO events(audience,actor,event,account,team,scope,role)
            VALUES($1,$2,'product_login',$2,$3,$4,'member')",
            &[&self.cfg.audience, &g.account, &g.team, &g.scope],
        )
        .await?;
        tx.commit().await?;
        let mut callback = url::Url::parse(&app.redirect_uri).map_err(|_| Error::Invalid)?;
        callback
            .query_pairs_mut()
            .append_pair("code", &code)
            .append_pair("state", &request.state);
        Ok(json!({"redirect":callback.as_str()}))
    }
    pub async fn exchange(&self, input: Exchange) -> Result<Value> {
        let app = self.authenticate(&input.client_id, &input.client_secret)?;
        if input.grant_type != "authorization_code"
            || input.redirect_uri != app.redirect_uri
            || !(43..=128).contains(&input.code_verifier.len())
            || !unreserved(&input.code_verifier)
        {
            return Err(Error::Invalid);
        }
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(input.code_verifier.as_bytes()));
        let access = opaque();
        let (_permit, db) = self.client().await?;
        // Atomic consumption. A code cannot be redeemed twice, even concurrently.
        let row = db
            .query_opt(
                "UPDATE product_access p SET digest=$1,challenge=NULL,
             expires_at=least(s.expires_at,clock_timestamp()+interval '15 minutes')
             FROM sessions s,accounts a,bindings b
             WHERE p.digest=$2 AND p.challenge=$3 AND p.expires_at>clock_timestamp()
             AND s.digest=p.session_digest AND s.audience=$4 AND s.expires_at>clock_timestamp()
             AND a.id=s.account AND a.enabled AND a.revision=s.revision AND s.provider_tag=$7
             AND b.id=p.binding AND b.role='member' AND b.account=a.id
             AND b.audience=$4 AND b.scope=$5 AND b.policy=$6 AND (b.valid_until IS NULL OR b.valid_until>clock_timestamp())
             RETURNING floor(extract(epoch FROM p.expires_at-clock_timestamp()))::int",
                &[
                    &hash(&access),
                    &hash(&input.code),
                    &challenge,
                    &self.cfg.audience,
                    &app.scope(),
                    &app.policy(),
                    &self.session_tag()?,
                ],
            )
            .await?
            .ok_or(Error::Denied)?;
        Ok(
            json!({"access_token":access,"token_type":"Bearer","expires_in":row.try_get::<_,i32>(0)?}),
        )
    }
    pub async fn resolve(&self, input: TokenRequest, revoke: bool) -> Result<Value> {
        let app = self.authenticate(&input.client_id, &input.client_secret)?;
        let (_permit, db) = self.client().await?;
        let key = hash(&input.token);
        if revoke {
            db.execute("DELETE FROM product_access p USING bindings b WHERE p.digest=$1 AND p.challenge IS NULL
                AND p.binding=b.id AND b.audience=$2 AND b.scope=$3 AND b.policy=$4",
                &[&key,&self.cfg.audience,&app.scope(),&app.policy()]).await?;
            return Ok(json!({}));
        }
        let row = db
            .query_opt(
                "SELECT a.id,b.team,extract(epoch FROM p.expires_at)::bigint,b.product_role
             FROM product_access p JOIN sessions s ON s.digest=p.session_digest
             JOIN accounts a ON a.id=s.account JOIN bindings b ON b.id=p.binding
             WHERE p.digest=$1 AND p.challenge IS NULL AND p.expires_at>clock_timestamp()
             AND s.audience=$2 AND s.expires_at>clock_timestamp() AND a.revision=s.revision
             AND a.enabled AND s.provider_tag=$5 AND b.account=a.id
             AND b.audience=$2 AND b.scope=$3 AND b.policy=$4 AND b.role='member' AND (b.valid_until IS NULL OR b.valid_until>clock_timestamp())",
                &[
                    &key,
                    &self.cfg.audience,
                    &app.scope(),
                    &app.policy(),
                    &self.session_tag()?,
                ],
            )
            .await?;
        self.finish_check(db);
        match row {
            Some(r) => {
                let mut claims = json!({"active":true,"iss":self.cfg.audience,"aud":app.client_id,
                    "sub":r.try_get::<_,String>(0)?,"team":r.try_get::<_,String>(1)?,"exp":r.try_get::<_,i64>(2)?});
                let role = r.try_get::<_, Option<String>>(3)?;
                if !app.accepts_role(role.as_deref()) {
                    return Ok(json!({"active":false}));
                }
                if let Some(role) = role {
                    // Older clients ignore extra claims. A named role must never
                    // be consumed as an unrestricted legacy account mapping.
                    if input.role_protocol.as_deref() != Some("1") {
                        return Ok(json!({"active":false}));
                    }
                    claims["product_role"] = json!(role);
                }
                Ok(claims)
            }
            None => Ok(json!({"active":false})),
        }
    }
}
