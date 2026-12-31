# Set up team access in Agent Manager

This guide covers the source build. Use a private test deployment before enabling team access for real users.

## Choose who owns sign-in

- **Unmanaged** installations keep their existing local account setup. Manager requires no identity database, directory or extra service. Leave `team-access.json` absent.
- **Managed** installations use Manager for human authentication. Manager checks passwords, OpenLDAP, Active Directory or Google, stores assignments in PostgreSQL and revokes sessions. Each product must implement and explicitly enable the [managed sign-in contract](managed-sign-in.md). Enrolling a machine, adding an app URL or installing Manager does not change a product's login.

Owners and team members can [add passkeys and authenticator codes](sign-in-security.md). Managed products use the same verified session.

The existing Manager owner administers access and retains recovery access. Never distribute the owner password or host API key to teammates. Keep the Manager listener on loopback. Use the existing [HTTPS origin setting](service.md) and a private TLS reverse proxy for network access. Preserve Host and Origin and exclude login requests, authorization codes and tokens from logs.

## Prepare PostgreSQL

Create the existing [Manager owner](service.md#create-your-first-owner) first. Use a dedicated database per Manager installation. The examples use `teamdb`. Have a PostgreSQL administrator configure verified TLS, SCRAM-SHA-256 and channel binding. In psql connected to the new database, run once as its administrator.

```sql
SET password_encryption = 'scram-sha-256';
CREATE ROLE soulsteads_identity LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;
\password soulsteads_identity
GRANT CONNECT ON DATABASE teamdb TO soulsteads_identity;
CREATE SCHEMA soulsteads_identity AUTHORIZATION soulsteads_identity;
REVOKE ALL ON SCHEMA soulsteads_identity FROM PUBLIC;
```

Keep this login exclusive to Manager. The schema owner can change identities and permissions. Protect database backups like account records.

On the Manager host, set `ROOT` to the private directory already containing the owner account.

```bash
ROOT="$HOME/.soulsteads/manager"
umask 077
"${EDITOR:-vi}" "$ROOT/team-access.json"
chmod 600 "$ROOT/team-access.json"
```

Supply the following fields. Replace the host and password in the private file. Use a permanent, unique `manager.` identifier of at most 64 characters. Initialization binds the schema to that identifier. The default trust store accepts public roots. For an internal CA, include an additional `ca_pem` string containing the CA certificate with JSON-escaped newlines inside the relevant connection object.

```json
{
  "audience": "manager.studio",
  "postgres": {
    "host": "pg.internal.example",
    "port": 5432,
    "database": "teamdb",
    "password": "REPLACE_IN_PRIVATE_FILE"
  }
}
```

For a version 1, 2 or 3 schema, [upgrade the store](federated-login.md#upgrade-an-earlier-team-database) first. For a new installation, initialize the empty schema once and create a named account. Passwords require 15 or more characters and at most 512 UTF-8 bytes. Manager uses salted Argon2id verifiers.

```bash
soulsteads-agent-manager team "$ROOT" init
soulsteads-agent-manager team "$ROOT" create alex
soulsteads-agent-manager team "$ROOT" list
```

The list shows an enabled account and its stable ID. Sign-in requires at least one grant. Restart Manager after editing the profile. For a foreground installation, run `soulsteads-agent-manager serve "$ROOT"` when no other instance is using that directory. An invalid profile stops startup. A database outage denies team access while leaving the owner's separate login available.

## Assign a role

Sign in as the owner. Open **Team access → People and roles** in the sidebar or use **Settings → Team access**. See [product roles and group access](managed-authorization.md) for applications, directory sync and Gateway workloads. Choose an account, a stable team ID, a resource and a role. Select **Assign role** and confirm. Team IDs are case-sensitive identifiers. Keep them stable and never reuse one for a different group. One resource belongs to one team at a time. A person can have different roles on different resources.

This version supports up to 1,000 accounts including disabled users, 4,096 assignments and 128 registered application instances per Manager. Each account can hold one role per resource.

| Role | Scope | Permitted operations |
| --- | --- | --- |
| Viewer | One local resource | Check kind, path presence, listening status and service state |
| Auditor | One local resource | Viewer access and the last 100 team control receipts for that resource, team and policy |
| Operator | One controllable local service | Viewer access and host-approved start, stop and restart |
| Member | One registered application instance | Approve sign-in to that product. The product checks its own permissions |
| Owner | The existing Manager account | Administer assignments and accounts, subject to existing host and Vault checks |

A team session has no global inventory, settings, SSH, Vault, software installation, container control, CLI check, backup or operator launch privileges. Local machine policies must be owner-private. Operator grants additionally require a unit with `control = true`. Assigning control of a shared service affects every agent using it. Editing the policy or changing its path invalidates the matching grant until the reviewed policy matches again. Revoke and reassign to approve changes.

For CLI administration, use the account ID from `list` and the scope from `access`. Replace the sample values with those printed for your installation.

```bash
soulsteads-agent-manager team "$ROOT" access
soulsteads-agent-manager team "$ROOT" grant "$ACCOUNT_ID" engineering viewer local/console
soulsteads-agent-manager team "$ROOT" access
soulsteads-agent-manager team "$ROOT" set-role "$BINDING_ID" auditor
soulsteads-agent-manager team "$ROOT" access
soulsteads-agent-manager team "$ROOT" revoke "$NEW_BINDING_ID"
```

To change a local service role, choose the new role beside the assignment in **Settings → Team access**, then select **Change role**. Manager checks the current host policy and replaces the role in one transaction. The account, team and service stay the same. Use the new binding ID from `access` for further edits. If another owner action already changed the assignment, refresh before retrying. For an assignment marked **Needs review**, inspect the new host policy before revoking and granting access again. Application assignments only support **Member**.

Each edit ends the affected user's sessions. An already dispatched action can still finish. Check its outcome before considering another action. To confirm the new role, have the teammate sign in at `/team`, check the assignments and select **Check status**.

## Use OpenLDAP

Add an optional top-level `openldap` object to the private profile. The supported directory layout has a single people subtree with a `uid` naming attribute. Use an LDAPS endpoint and a certificate matching its host.

```json
{
  "url": "ldaps://directory.internal.example:636",
  "people_dn": "ou=people,dc=internal,dc=example"
}
```

Get the person's immutable `entryUUID` from your directory administrator. Provision the corresponding exact username.

```bash
soulsteads-agent-manager team "$ROOT" create ivy --ldap-entry-uuid "$ENTRY_UUID"
```

Restart after changing the profile, then grant a role. Manager binds as the user and reads that entry's own `entryUUID`. Permit that base lookup in the directory ACL. No directory password is stored. A failed directory login cannot fall back to a local password. No automatic directory enrollment or group-role synchronization is enabled. See [Active Directory and Google](federated-login.md) for domain and Google Workspace enrollment.

## Revoke and review

Under **Settings → Team access → Accounts and sign-in access**, the owner can see how many Manager sessions each enabled account has. The count excludes product sessions. Select **Refresh access** to update it.

Select **Sign out everywhere** to end all Manager sessions for one account, cancel pending product codes and invalidate issued product tokens. Connected products check access on their next protected request. The person can sign in again with the same roles. To prevent sign-in, select **Disable**. Re-enabling restores any remaining grants. Use the CLI for password resets.

```bash
soulsteads-agent-manager team "$ROOT" disable alex
soulsteads-agent-manager team "$ROOT" enable alex
soulsteads-agent-manager team "$ROOT" reset-password alex
soulsteads-agent-manager team "$ROOT" revoke-sessions alex
soulsteads-agent-manager team "$ROOT" audit
```

Sessions expire after one hour and are limited to eight per account. Manager rechecks active membership and revision on each request and again before service dispatch. Directory passwords are verified at login. For immediate offboarding, disable the account in Manager as well as in LDAP. Login attempts are limited per process to ten per username and 120 total per minute. Apply deployment-level rate limits at ingress too.

The PostgreSQL `events` table records account changes, grants, sign-in events and scope or role denials. The CLI prints the last 100. New role changes record the resulting role as `set_role`. Forced sign-outs appear as `revoke_sessions`. The actor identifies the owner interface (`manager-owner`) or the local CLI (`manager-host`).

The local activity journal records action tickets and outcomes joined to actor and assignment IDs in `team_activity`. Restrict access and set retention for both stores. For recovery, stop access first, restore both stores consistently, invalidate restored sessions and review assignments before reopening. Switching a product to unmanaged mode requires a deliberate local recovery procedure.

## Verify changes in a disposable environment

Use a fresh database with an empty, prepared schema and a test profile as above. Never point these tests at a real deployment. The API test initializes tables and the browser test adds accounts. Supply `TEAM_LDAP_UUID` and `TEAM_LDAP_PASSWORD` for the disposable LDAP user `ivy` to exercise directory sign-in. Run the browser test using Playwright and Chromium with the test-only systemctl shim.

```bash
cargo build --locked
python3 -B tests/team_access.py target/debug/soulsteads-agent-manager "$TEST_PROFILE"
MANAGER_ACTIVATION_FIXTURE_SYSTEMCTL="$PWD/tests/team-systemctl.py" cargo build --locked --features activation-fixture
node tests/team-browser.cjs target/debug/soulsteads-agent-manager "$TEST_PROFILE"
cargo build --locked
```

Expect PASS messages covering unmanaged mode, role boundaries, revocation, product handoff, outage recovery and simulated service controls. The browser test also simulates an HTTPS proxy and two product callbacks. It verifies one login, separate approvals, isolation between products and shared logout. Never deploy the fixture binary.
