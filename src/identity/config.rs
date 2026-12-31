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
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Directory {
    url: url::Url,
    people_dn: String,
    ca_pem: Option<String>,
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
        }
        Ok(config)
    }

    pub async fn check_store(&self, client: &Client) -> Result<()> {
        client
            .query_one(
                "SELECT 1 FROM schema_version WHERE version=1 AND audience=$1",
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
        client
            .query_one(
                "SELECT 1 FROM pg_roles WHERE rolname = current_user
            AND current_user = 'soulsteads_identity' AND current_schema() = 'soulsteads_identity'
            AND NOT (rolsuper OR rolcreaterole OR rolcreatedb OR rolreplication OR rolbypassrls)
            AND (SELECT nspowner FROM pg_namespace WHERE nspname=current_schema()) = oid",
                &[],
            )
            .await?;
        Ok(client)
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
        let dn = format!("uid={},{}", ldap3::dn_escape(username), self.people_dn);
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
            let (entries, _) = ldap
                .search(&dn, Scope::Base, "(objectClass=*)", vec!["entryUUID"])
                .await
                .and_then(|result| result.success())
                .map_err(|_| Error::Unavailable)?;
            if entries.len() != 1 {
                return Ok(false);
            }
            let entry = SearchEntry::construct(entries.into_iter().next().unwrap());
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

#[cfg(test)]
mod tests {
    use super::*;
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
            };
            assert_eq!(dir.validate().is_ok(), valid);
        }
    }
}
