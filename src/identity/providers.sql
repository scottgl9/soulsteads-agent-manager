-- Run in the same transaction on both initial setup and a v1 upgrade.
ALTER TABLE accounts DROP CONSTRAINT accounts_check,
    ADD COLUMN ad_guid text UNIQUE,
    ADD COLUMN google_sub text COLLATE "C" UNIQUE,
    ADD CONSTRAINT one_login_method CHECK (num_nonnulls(password_hash,ldap_uuid,ad_guid,google_sub) = 1);
-- Terminate any previous sessions and dependent product grants at cutover.
DELETE FROM sessions;
ALTER TABLE sessions ADD COLUMN provider_tag text NOT NULL;
ALTER TABLE schema_version DROP CONSTRAINT schema_version_version_check;
UPDATE schema_version SET version=2;
ALTER TABLE schema_version ADD CONSTRAINT schema_version_version_check CHECK (version = 2);
