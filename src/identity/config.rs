use super::{Error, Result};
use crate::config_postgres::PostgresProfile;
use ldap3::{LdapConnAsync, LdapConnSettings, Scope, SearchEntry};
use rustls::{ClientConfig, RootCertStore};
use serde::Deserialize;
use std::{io::Cursor, path::Path, sync::Arc, time::Duration};
use tokio::time::timeout;
use tokio_postgres::{
    Client,
    config::{ChannelBinding, SslMode},
};
use tokio_postgres_rustls::MakeRustlsConnect;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Config {
    pub audience: String,
    #[serde(default)]
    pub applications: Vec<super::products::Application>,
    postgres: PostgresProfile,
    pub openldap: Option<Directory>,
    pub active_directory: Option<Directory>,
    pub google: Option<super::google::Google>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Directory {
    url: url::Url,
    people_dn: String,
    ca_pem: Option<String>,
    upn_suffix: Option<String>,
}

fn tls(pem: Option<&str>) -> Result<ClientConfig> {
    let mut roots = RootCertStore::empty();
    if let Some(pem) = pem {
        for cert in rustls_pemfile::certs(&mut Cursor::new(pem)) {
            roots
                .add(cert.map_err(|_| Error::Invalid)?)
                .map_err(|_| Error::Invalid)?;
        }
        if roots.is_empty() {
            return Err(Error::Invalid);
        }
    } else {
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    }
    #[allow(deprecated)]
    ClientConfig::builder_with_provider(rustls::crypto::ring::default_provider().into())
        .with_safe_default_protocol_versions()
        .map(|builder| builder.with_root_certificates(roots).with_no_client_auth())
        .map_err(|_| Error::Invalid)
}

impl Config {
    pub fn read(path: &Path) -> Result<Self> {
        let text = crate::settings::read_private(path).map_err(|_| Error::Invalid)?;
        let config: Self = serde_json::from_str(&text).map_err(|_| Error::Invalid)?;
        if !super::name(&config.audience)
            || !config.audience.starts_with("manager.")
            || config.audience == "manager."
        {
            return Err(Error::Invalid);
        }
        let mut ids = std::collections::HashSet::new();
        let mut urls = std::collections::HashSet::new();
        if config.applications.len() > 128
            || !config
                .applications
                .iter()
                .all(|a| a.valid() && ids.insert(&a.client_id) && urls.insert(&a.redirect_uri))
        {
            return Err(Error::Invalid);
        }
        config.postgres.validate().map_err(|_| Error::Invalid)?;
        if let Some(directory) = &config.openldap {
            directory.validate()?;
            if directory.upn_suffix.is_some() {
                return Err(Error::Invalid);
            }
        }
        if let Some(ad) = &config.active_directory {
            ad.validate()?;
            if !ad.upn_suffix.as_deref().is_some_and(super::google::domain) {
                return Err(Error::Invalid);
            }
        }
        if let Some(google) = &config.google {
            google.validate()?;
        }
        Ok(config)
    }

    pub fn provider_tag(&self) -> String {
        use sha2::{Digest, Sha256};
        let profile = |d: &Directory| {
            format!(
                "{}\0{}\0{}\0{}",
                d.url,
                d.people_dn,
                d.upn_suffix.as_deref().unwrap_or_default(),
                d.ca_pem.as_deref().unwrap_or_default()
            )
        };
        format!(
            "{:x}",
            Sha256::digest(format!(
                "{:?}",
                (
                    self.openldap.as_ref().map(profile),
                    self.active_directory.as_ref().map(profile),
                    self.google.as_ref().map(|g| g.identity())
                )
            ))
        )
    }
    pub async fn check_store(&self, client: &Client) -> Result<()> {
        client
            .query_one(
                "SELECT 1 FROM schema_version WHERE version=3 AND audience=$1",
                &[&self.audience],
            )
            .await?;
        Ok(())
    }

    pub async fn connect(&self) -> Result<Client> {
        let profile = &self.postgres;
        let connector = MakeRustlsConnect::new(tls(profile.ca_pem.as_deref())?);
        let mut db = tokio_postgres::Config::new();
        db.host(&profile.host).port(profile.port).dbname(&profile.database)
            .user("soulsteads_identity").password(&profile.password)
            .application_name("soulsteads-manager-identity")
            .ssl_mode(SslMode::Require).channel_binding(ChannelBinding::Require)
            .options("-c search_path=soulsteads_identity -c statement_timeout=4000 -c lock_timeout=2000 -c idle_in_transaction_session_timeout=5000");
        let (client, conn) = timeout(Duration::from_secs(4), db.connect(connector))
            .await
            .map_err(|_| Error::Unavailable)??;
        tokio::spawn(async move {
            let _ = conn.await;
        });
        Self::verify_role(&client).await?;
        Ok(client)
    }

    pub(super) async fn verify_role(client: &Client) -> Result<()> {
        client
            .query_one(
                "SELECT 1 FROM pg_roles WHERE rolname = current_user
            AND current_user = 'soulsteads_identity' AND current_schema() = 'soulsteads_identity'
            AND NOT (rolsuper OR rolcreaterole OR rolcreatedb OR rolreplication OR rolbypassrls)
            AND (SELECT nspowner FROM pg_namespace WHERE nspname=current_schema()) = oid",
                &[],
            )
            .await?;
        Ok(())
    }
}

impl Directory {
    fn validate(&self) -> Result<()> {
        if self.url.scheme() != "ldaps"
            || self.url.host().is_none()
            || !self.url.username().is_empty()
            || self.url.password().is_some()
            || !matches!(self.url.path(), "" | "/")
            || self.url.query().is_some()
            || self.url.fragment().is_some()
            || self.people_dn.trim().is_empty()
            || self.people_dn.len() > 1024
            || self.people_dn.chars().any(char::is_control)
        {
            return Err(Error::Invalid);
        }
        tls(self.ca_pem.as_deref())?;
        Ok(())
    }

    pub async fn verify(&self, username: &str, password: &str, expected: &str) -> Result<bool> {
        if !super::name(username) || password.is_empty() || password.contains('\0') {
            return Ok(false);
        }
        // No service bind, directory search filter from the client or anonymous bind.
        let ad = self.upn_suffix.is_some();
        let dn = match &self.upn_suffix {
            None => format!("uid={},{}", ldap3::dn_escape(username), self.people_dn),
            Some(suffix) => format!("{username}@{suffix}"),
        };
        let settings = LdapConnSettings::new().set_config(Arc::new(tls(self.ca_pem.as_deref())?));
        let (connection, mut ldap) = LdapConnAsync::with_settings(settings, self.url.as_str())
            .await
            .map_err(|_| Error::Unavailable)?;
        let driver = tokio::spawn(async move {
            let _ = connection.drive().await;
        });
        let verified = async {
            let bind = ldap
                .simple_bind(&dn, password)
                .await
                .map_err(|_| Error::Unavailable)?;
            if bind.rc != 0 {
                return Ok(false);
            }
            let (base, scope, filter, attribute) = if ad {
                (
                    &self.people_dn,
                    Scope::Subtree,
                    format!(
                        "(&(objectClass=user)(userPrincipalName={}))",
                        ldap3::ldap_escape(&dn)
                    ),
                    "objectGUID",
                )
            } else {
                (&dn, Scope::Base, "(objectClass=*)".into(), "entryUUID")
            };
            let (entries, _) = ldap
                .search(base, scope, &filter, vec![attribute])
                .await
                .and_then(|result| result.success())
                .map_err(|_| Error::Unavailable)?;
            if entries.len() != 1 {
                return Ok(false);
            }
            let entry = SearchEntry::construct(entries.into_iter().next().unwrap());
            if ad {
                return Ok(ad_matches(&entry, expected));
            }
            Ok(entry.attrs.iter().any(|(key, values)| {
                key.eq_ignore_ascii_case("entryUUID")
                    && values.len() == 1
                    && values[0].eq_ignore_ascii_case(expected)
            }))
        }
        .await;
        driver.abort();
        verified
    }
}

// AD stores the first three objectGUID fields in little-endian order.
// ldap3 returns valid UTF-8 bytes in attrs even for a binary attribute.
fn ad_matches(entry: &SearchEntry, expected: &str) -> bool {
    let mut values = entry
        .bin_attrs
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case("objectGUID"))
        .flat_map(|(_, v)| v.iter().map(Vec::as_slice))
        .chain(
            entry
                .attrs
                .iter()
                .filter(|(k, _)| k.eq_ignore_ascii_case("objectGUID"))
                .flat_map(|(_, v)| v.iter().map(String::as_bytes)),
        );
    let Some(bytes) = values.next() else {
        return false;
    };
    values.next().is_none()
        && uuid::Uuid::from_slice_le(bytes).is_ok_and(|g| g.to_string() == expected)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ad_guid_uses_directory_byte_order_and_one_value() {
        let id = uuid::Uuid::new_v4();
        let mut entry = SearchEntry {
            dn: "cn=test".into(),
            attrs: Default::default(),
            bin_attrs: Default::default(),
        };
        entry
            .bin_attrs
            .insert("objectGUID".into(), vec![id.to_bytes_le().to_vec()]);
        assert!(ad_matches(&entry, &id.to_string()));
        assert!(!ad_matches(&entry, &uuid::Uuid::new_v4().to_string()));
        entry
            .attrs
            .insert("objectguid".into(), vec!["second".into()]);
        assert!(!ad_matches(&entry, &id.to_string()));
    }

    #[test]
    fn only_dedicated_ldaps_endpoints() {
        for (uri, valid) in [
            ("ldap://directory.example", false),
            ("ldaps://directory.example:636", true),
            ("ldaps://user@directory.example", false),
            ("ldaps://directory.example/dc=test", false),
        ] {
            let dir = Directory {
                url: uri.parse().unwrap(),
                people_dn: "ou=people,dc=test".into(),
                ca_pem: None,
                upn_suffix: None,
            };
            assert_eq!(dir.validate().is_ok(), valid);
        }
    }
}
