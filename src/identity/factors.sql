-- Apply under the schema version lock. Earlier servers cannot issue a
-- password-only session after enrollment.
DELETE FROM sessions;
ALTER TABLE sessions ADD COLUMN authenticated_at timestamptz NOT NULL DEFAULT clock_timestamp();
ALTER TABLE accounts ADD COLUMN factors text;
CREATE TABLE passkey_owners (
    credential bytea PRIMARY KEY,
    account text NOT NULL REFERENCES accounts(id) ON DELETE CASCADE
);
ALTER TABLE schema_version DROP CONSTRAINT schema_version_version_check;
UPDATE schema_version SET version=3;
ALTER TABLE schema_version ADD CONSTRAINT schema_version_version_check CHECK (version = 3);
