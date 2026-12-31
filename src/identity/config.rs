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
    #[serde(default)]
    pub group_readers: super::groups::Readers,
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
        config.group_readers.validate(&config)?;
        Ok(config)
    }

    pub fn directory_tag(&self) -> String {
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
    pub fn provider_tag(&self) -> String {
        use sha2::{Digest, Sha256};
        let tag = self.directory_tag();
        let roles: Vec<_> = self
            .applications
            .iter()
            .filter(|a| !a.roles.is_empty())
            .map(|a| (&a.client_id, &a.roles))
            .collect();
        let readers = self.group_readers.enabled();
        if roles.is_empty() && readers.is_empty() {
            tag
        } else {
            format!(
                "{:x}",
                Sha256::digest(format!("{tag}/{roles:?}/{readers:?}"))
            )
        }
    }
    pub async fn check_store(&self, client: &Client) -> Result<()> {
        client
            .query_one(
                "SELECT 1 FROM schema_version WHERE version=4 AND audience=$1",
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
    ad_id(entry).as_deref() == Some(expected)
}
fn ad_id(entry: &SearchEntry) -> Option<String> {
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
    let bytes = values.next()?;
    if values.next().is_some() {
        return None;
    }
    uuid::Uuid::from_slice_le(bytes)
        .ok()
        .map(|id| id.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ad_filter_selects_direct_members_and_excludes_disabled_accounts() {
        let filter = ad_member_filter("CN=Ops (EU),DC=example,DC=org");
        assert!(filter.contains("(!(userAccountControl:1.2.840.113556.1.4.803:=2))"));
        assert!(
            filter
                .to_ascii_lowercase()
                .contains(r"(memberof=cn=ops \28eu\29,dc=example,dc=org)")
        );
    }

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

impl Directory {
    // Read only direct memberships. Groups supplied by administrators are
    // complete DNs, never partial LDAP filters. The base lookup also supports
    // OpenLDAP deployments without the optional memberOf overlay.
    pub(super) async fn members(
        &self,
        reader: &super::groups::Bind,
        group: &str,
    ) -> Result<std::collections::HashSet<String>> {
        let settings = LdapConnSettings::new().set_config(Arc::new(tls(self.ca_pem.as_deref())?));
        let (connection, mut ldap) = LdapConnAsync::with_settings(settings, self.url.as_str())
            .await
            .map_err(|_| Error::Unavailable)?;
        let driver = tokio::spawn(async move {
            let _ = connection.drive().await;
        });
        let result = self.read_members(&mut ldap, reader, group).await;
        driver.abort();
        result
    }

    async fn read_members(
        &self,
        ldap: &mut ldap3::Ldap,
        reader: &super::groups::Bind,
        group: &str,
    ) -> Result<std::collections::HashSet<String>> {
        ldap.simple_bind(&reader.dn, &reader.password)
            .await
            .and_then(|r| r.success())
            .map_err(|_| Error::Unavailable)?;
        let mut ids = std::collections::HashSet::new();
        if self.upn_suffix.is_some() {
            let (entries, _) = ldap
                .search(
                    &self.people_dn,
                    Scope::Subtree,
                    &ad_member_filter(group),
                    vec!["objectGUID"],
                )
                .await
                .and_then(|r| r.success())
                .map_err(|_| Error::Unavailable)?;
            for row in entries {
                ids.insert(ad_id(&SearchEntry::construct(row)).ok_or(Error::Unavailable)?);
            }
            return Ok(ids);
        }
        let (mut groups, _) = ldap
            .search(
                group,
                Scope::Base,
                "(|(objectClass=groupOfNames)(objectClass=groupOfUniqueNames))",
                vec!["member", "uniqueMember"],
            )
            .await
            .and_then(|r| r.success())
            .map_err(|_| Error::Unavailable)?;
        if groups.len() != 1 {
            return Err(Error::Unavailable);
        }
        let entry = SearchEntry::construct(groups.remove(0));
        let suffix = format!(",{}", self.people_dn.to_ascii_lowercase());
        let members: Vec<_> = entry
            .attrs
            .iter()
            .filter(|(k, _)| {
                k.eq_ignore_ascii_case("member") || k.eq_ignore_ascii_case("uniqueMember")
            })
            .flat_map(|(_, values)| values)
            .collect();
        if members.len() > 1000 {
            return Err(Error::Unavailable);
        }
        for dn in members {
            if !dn.to_ascii_lowercase().ends_with(&suffix) {
                continue;
            }
            let (entries, _) = ldap
                .search(dn, Scope::Base, "(objectClass=*)", vec!["entryUUID"])
                .await
                .and_then(|r| r.success())
                .map_err(|_| Error::Unavailable)?;
            for row in entries {
                let user = SearchEntry::construct(row);
                let values = user
                    .attrs
                    .iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case("entryUUID"))
                    .map(|(_, v)| v)
                    .ok_or(Error::Unavailable)?;
                if values.len() != 1 {
                    return Err(Error::Unavailable);
                }
                ids.insert(
                    uuid::Uuid::parse_str(&values[0])
                        .map_err(|_| Error::Unavailable)?
                        .to_string(),
                );
            }
        }
        Ok(ids)
    }
}

fn ad_member_filter(group: &str) -> String {
    format!(
        "(&(objectClass=user)(!(userAccountControl:1.2.840.113556.1.4.803:=2))(memberOf={}))",
        ldap3::ldap_escape(group)
    )
}
