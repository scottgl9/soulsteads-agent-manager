-- Run only on explicit initialization of a new, dedicated schema.
CREATE TABLE schema_version (version integer PRIMARY KEY CHECK (version = 1), audience text NOT NULL);
CREATE TABLE accounts (
    id text PRIMARY KEY,
    username text COLLATE "C" UNIQUE NOT NULL,
    password_hash text,
    ldap_uuid text UNIQUE,
    enabled boolean NOT NULL DEFAULT true,
    revision bigint NOT NULL DEFAULT 1 CHECK (revision > 0),
    CHECK ((password_hash IS NULL) <> (ldap_uuid IS NULL))
);
CREATE TABLE sessions (
    digest bytea PRIMARY KEY CHECK (octet_length(digest) = 32),
    audience text NOT NULL,
    account text NOT NULL REFERENCES accounts(id),
    revision bigint NOT NULL,
    expires_at timestamptz NOT NULL
);
CREATE INDEX sessions_by_account ON sessions(account, audience);
CREATE INDEX sessions_by_expiry ON sessions(expires_at);
CREATE TABLE resources (
    audience text NOT NULL,
    scope text NOT NULL,
    team text NOT NULL,
    PRIMARY KEY (audience, scope),
    UNIQUE (audience, scope, team)
);
CREATE TABLE bindings (
    id text PRIMARY KEY,
    account text NOT NULL REFERENCES accounts(id),
    audience text NOT NULL,
    scope text NOT NULL,
    team text NOT NULL,
    role text NOT NULL CHECK (role IN ('viewer','operator','auditor','member')),
    policy text NOT NULL CHECK (policy ~ '^[0-9a-f]{64}$'),
    UNIQUE (account, audience, scope),
    FOREIGN KEY (audience, scope, team) REFERENCES resources(audience, scope, team)
);
CREATE TABLE events (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    occurred timestamptz NOT NULL DEFAULT clock_timestamp(),
    audience text NOT NULL,
    actor text NOT NULL,
    event text NOT NULL,
    account text REFERENCES accounts(id),
    team text,
    scope text,
    role text
);
-- Only digests leave the service process for storage. Logout and binding
-- revocation cascade to both pending codes and product access tokens.
CREATE TABLE product_access (
    digest bytea PRIMARY KEY CHECK (octet_length(digest)=32),
    session_digest bytea NOT NULL REFERENCES sessions(digest) ON DELETE CASCADE,
    binding text NOT NULL REFERENCES bindings(id) ON DELETE CASCADE,
    challenge text,
    expires_at timestamptz NOT NULL
);
CREATE INDEX product_sessions ON product_access(session_digest);
CREATE INDEX product_bindings ON product_access(binding);
