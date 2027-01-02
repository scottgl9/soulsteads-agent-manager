-- A v3 process must not issue unscoped sessions against role-aware grants.
DELETE FROM sessions;
CREATE TABLE directory_rules (
    id text PRIMARY KEY,
    audience text NOT NULL,
    provider text NOT NULL CHECK (provider IN ('openldap','active_directory','google')),
    group_key text NOT NULL,
    scope text NOT NULL,
    team text NOT NULL,
    role text NOT NULL CHECK (role IN ('viewer','operator','auditor','member')),
    product_role text,
    policy text NOT NULL,
    provider_tag text NOT NULL,
    UNIQUE(audience,provider,group_key,scope),
    FOREIGN KEY(audience,scope,team) REFERENCES resources(audience,scope,team)
);
ALTER TABLE bindings ADD COLUMN product_role text,
    ADD COLUMN directory_rule text REFERENCES directory_rules(id),
    ADD COLUMN valid_until timestamptz,
    ADD CONSTRAINT role_scope CHECK(product_role IS NULL OR role='member'),
    ADD CONSTRAINT leased_membership CHECK((directory_rule IS NULL)=(valid_until IS NULL));
CREATE INDEX group_bindings ON bindings(directory_rule);
CREATE TABLE directory_sync (
    singleton boolean PRIMARY KEY CHECK(singleton),
    revision bigint NOT NULL DEFAULT 0,
    checked_at timestamptz,
    failures integer NOT NULL DEFAULT 0,
    conflicts integer NOT NULL DEFAULT 0
);
INSERT INTO directory_sync(singleton) VALUES(true);
CREATE TABLE workloads (
    id text PRIMARY KEY,
    audience text NOT NULL,
    client_id text NOT NULL,
    policy text NOT NULL,
    team text NOT NULL,
    kind text NOT NULL CHECK(kind IN ('agent','service')),
    agent text NOT NULL,
    fingerprint text NOT NULL CHECK(fingerprint ~ '^[0-9a-f]{64}$'),
    routes text[] NOT NULL CHECK(cardinality(routes) BETWEEN 1 AND 128),
    UNIQUE(audience,client_id,agent),
    UNIQUE(audience,client_id,fingerprint)
);
ALTER TABLE schema_version DROP CONSTRAINT schema_version_version_check;
UPDATE schema_version SET version=4;
ALTER TABLE schema_version ADD CONSTRAINT schema_version_version_check CHECK (version=4);
