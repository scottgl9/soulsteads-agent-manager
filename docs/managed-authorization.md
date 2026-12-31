# Assign product roles, directory groups and workloads

Use this guide after [setting up Manager sign-in](managed-products.md). Back up your PostgreSQL identity database and [upgrade to schema 4](federated-login.md#upgrade-an-earlier-team-database) with earlier Manager processes stopped. The upgrade ends sessions and preserves existing accounts and grants. Applications without a role catalog retain their previous behavior. Standalone installations keep their own authentication.

## Review access in the web console

Sign in as the owner and open **Team access** in the sidebar. You can also manage the same permissions from **Settings**. Use **Refresh access** after edits made elsewhere.

- **People and roles** lets you filter by account, team, resource or role. Expand **Accounts and sign-in access** to check login methods, MFA enrollment and active sessions. Review direct and group grants under **Current assignments**.
- **Applications** shows the registered destinations, named roles and which roles require MFA. **Sign-in only** means the application still uses the original subject mapping.
- **Directory groups** shows configured mappings, the latest refresh, failures and conflicting grants. Fix an overdue refresh before relying on directory access.
- **Agents and services** lists the registered certificate fingerprints and allowed routes. A registration shows the Manager configuration. Check the Gateway host separately to confirm enforcement.

Team members see their own roles and how they were assigned at `/team`. The consent prompt identifies the product and role before they continue.

## Select the local permissions for a person

1. Provision a separate enabled account for each person and permitted role in the product. For example, give `sam-view` viewer access and `sam-ops` operator access on Gateway. Check the local permissions before you make them available. The product continues to enforce them.
2. Deploy the updated product. In its private `manager-auth.json`, use the same immutable Manager subject for each of that person's options. Use the real UUID from `team "$ROOT" list`. A single-owner console accepts just one mapping.

```json
"principals": [
  {"subject":"7bd52b25-fe7c-4e6a-8338-9f1760741c81","role":"viewer","account":"sam-view"},
  {"subject":"7bd52b25-fe7c-4e6a-8338-9f1760741c81","role":"operator","account":"sam-ops"}
]
```

3. Add the following field to the corresponding application in Manager's private `team-access.json` and restart both services.

```json
"roles": {"viewer":false, "operator":true}
```

A value of `true` requires [MFA](sign-in-security.md) at Manager sign-in for anyone holding that role. A value of `false` leaves other MFA requirements in force. Changing the catalog invalidates existing sessions. An older product client, missing role, unknown mapping or disabled local account cannot use the named grant. When converting an existing grant, use **Change product role** before asking the person to sign in again.

4. In **Settings → Team access**, choose the person, team, application and product role. Select **Assign role**. You can also use the CLI. The examples assume an application registered as `gateway`.

```bash
soulsteads-agent-manager team "$ROOT" grant "$ACCOUNT_ID" alpha member app:gateway --product-role viewer
soulsteads-agent-manager team "$ROOT" access
soulsteads-agent-manager team "$ROOT" set-product-role "$BINDING_ID" operator
```

The last command replaces a direct assignment, rotates the binding ID and terminates the person's existing sessions and product tokens. Verify the new role in the product after signing in again. Each product checks the subject and role on protected requests. Changing a product's local account permissions changes what that mapping can do, so keep local administration restricted.

## Assign directory groups

First link each account to its immutable [OpenLDAP entryUUID](team-access.md) or [AD objectGUID or Google subject](federated-login.md). Group sync manages grants for enabled, linked people. It never creates login accounts by name or email. Use direct groups and a dedicated read-only identity per directory. Include only readers for configured providers at the top level of private `team-access.json` (0600). Keep real secrets out of shell history and diagnostics.

```json
"group_readers": {
  "openldap": {"dn":"cn=reader,dc=example,dc=org","password":"REPLACE"},
  "active_directory": {"dn":"CN=Reader,OU=Services,DC=example,DC=org","password":"REPLACE"},
  "google_refresh_token":"REPLACE_WITH_OFFLINE_TOKEN"
}
```

- OpenLDAP uses LDAPS and reads `groupOfNames.member` or `groupOfUniqueNames.uniqueMember`. Grant read access to the group and `entryUUID` under the configured people DN. Use matching DN spelling and at most 1,000 direct members.
- Active Directory uses LDAPS and direct `memberOf` membership under the configured people DN. Grant read access to `objectGUID`, `memberOf` and account state. Disabled accounts are excluded. Keep results within the server search limit.
- For Google Workspace, authorize a delegated administrator for offline access using the configured Google OAuth client and the `https://www.googleapis.com/auth/admin.directory.group.member.readonly` scope. Enable the Admin SDK Directory API. Use the immutable group ID. Only active direct users count. The reader accepts up to 50 pages of 100 results.

Restart Manager. As the owner, open **Team access → Directory groups**, choose a **Directory provider**, enter the full group DN or Google group ID and select **Map group**. Use **Sync groups now** to check the result.

```bash
soulsteads-agent-manager team "$ROOT" map-group openldap 'cn=ops,dc=example,dc=org' alpha member app:gateway --product-role operator
soulsteads-agent-manager team "$ROOT" sync-groups
soulsteads-agent-manager team "$ROOT" access
soulsteads-agent-manager team "$ROOT" unmap-group "$RULE_ID"
```

You can also map a local service role on a specific target, subject to host control policy. A direct grant takes precedence. Conflicting group roles for one account and scope yield no derived grant. A lookup failure withdraws derived grants for that provider and scope. Review failures and conflicts under **Directory groups**. Correct changed directory or resource settings and recreate outdated mappings. Unmapping withdraws grants from that rule immediately.

Manager refreshes every minute while running with a named owner. A refresh allows ten seconds per group and 45 seconds total. Membership grants expire after three minutes without renewal. Use **Disable** for immediate offboarding across all grants. Review direct assignments separately before enabling the account again.

## Restrict a Gateway workload

1. Add `"workloads":true` to the corresponding Manager application and restart Manager.
2. Configure Gateway's mutual TLS agent listener with the correct client CA and certificate-to-agent mapping. Record the lowercase SHA-256 fingerprint of the client leaf certificate in DER form. Choose individual route names allowed by Gateway policy. Use lowercase letters, digits, underscores and hyphens, starting with a letter or digit.
3. Use **Settings → Team access → Agents and services** or register the identity with the CLI.

```bash
PIN=$(openssl x509 -in client.pem -outform DER | openssl dgst -sha256 -r | cut -d ' ' -f 1)
soulsteads-agent-manager team "$ROOT" register-workload gateway alpha agent worker "$PIN" --route read
soulsteads-agent-manager team "$ROOT" access
```

4. With Gateway stopped, create an empty private `manager-workloads.required` file alongside `manager-auth.json` and the operator database. Restart Gateway. Verify the agent can request a short-lived key for `read` on the mutual TLS listener. A route allowed on only one side must be denied.

Use `service` for a background service. Both kinds require a unique name and certificate per client. They have no browser session. Gateway checks the team, registration and live permissions with Manager. Local restrictions and human approvals still apply. This mode supports named proxy routes and excludes browser automation and administrative issuance of workload keys.

```bash
soulsteads-agent-manager team "$ROOT" revoke-workload "$REGISTRATION_ID"
```

The next check denies the identity. Re-registering the same certificate creates a new registration and leaves old keys invalid. Manager outages deny requests. Retire the certificate locally as well when decommissioning an agent.

## Verify in isolation

Use a new empty test database, both debug binaries, Node.js, Playwright, Chromium and OpenSSL. Set `CHROMIUM` to the browser executable. For group checks, configure the OpenLDAP reader in the disposable profile and supply `TEAM_LDAP_UUID`, `TEAM_LDAP_PASSWORD` and `TEAM_LDAP_GROUP` for a disposable direct member named `ivy`.

```bash
node tests/authorization.cjs target/debug/soulsteads-agent-manager ../soulsteads-agent-gateway/target/debug/soulsteads-agent-gateway "$TEST_PROFILE"
```

Expect role replacement, token invalidation, MFA and mutual TLS checks to pass. Discard the database afterwards. For every dashboard, run the [coordinated test](managed-products.md#run-the-coordinated-acceptance-test) with `--product-roles`.
