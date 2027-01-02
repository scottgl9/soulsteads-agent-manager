# Enable Manager sign-in across an installation

Use the coordinated **source builds** listed below. An app in inventory or a link from the Manager dashboard alone does not enable managed authentication. Each instance opts in independently. Keep the same protected state directory through restarts, upgrades and restores.

## Choose the authority

In an unmanaged installation, omit the Manager profile, marker and any managed-only environment setting. The product uses its normal authentication. A managed installation has one Agent Manager identity database and a private client registration for each web application. People enter their password only at Manager or use its configured identity provider. Manager checks team membership, the application grant and the active session online. The product then checks the mapped account's current rights. Revoking either layer stops access.

Manager **Member** on an application grants sign-in. Never infer product roles from usernames, email addresses, directory groups or an unrelated service grant. Manager **Operator** can control only the explicitly assigned local services, subject to host policy. A Manager role alone cannot operate a Gateway route, read a conversation or approve a release.

## Prepare the installation

1. Set up [team access](team-access.md), including the PostgreSQL schema and verified TLS. Version 1, 2 and 3 deployments need the [version 4 upgrade](federated-login.md#upgrade-an-earlier-team-database). Configure OpenLDAP, Active Directory or Google at Manager as needed.
2. Provision the local roles below in a private environment. Choose the least privileged account for each person. Record its exact name and the immutable account ID returned by `soulsteads-agent-manager team "$ROOT" list`. Keep emergency administration separate from normal browser access.
3. Assign each service a distinct HTTPS **hostname**. Ports alone do not isolate browser cookies. Forward every path, including `/auth/manager/start` and `/auth/manager/callback`, to the same product instance. Preserve Host, Origin, cookies and Authorization. Strip proxy identity assertions, disable caching and keep callback queries, form bodies and credentials out of logs. Keep upstreams private. Set `SOULSTEADS_MANAGER_HTTPS_ORIGIN` on Manager.
4. [Register each instance](managed-sign-in.md#register-a-confidential-web-application) with a unique client ID, secret digest and exact callback. Grant the intended team members `member` on that instance's `app:CLIENT_ID`. Restart Manager after editing its profile. The product origin must match its registration without a trailing slash.
5. Stop the product. Back up its private state. Install `manager-auth.json` directly inside the indicated directory. Use the product service account, mode 0600, a private directory and trusted parent paths. Replace the sample fields. Store the actual URL-safe secret only in this private file and your credential store. The Manager registration contains its digest. For a private Manager TLS authority, add `ca_pem` with the PEM trust root as a JSON string.

```json
{
  "manager_origin": "https://manager.example.org",
  "product_origin": "https://board.example.org",
  "issuer": "manager.example",
  "client_id": "workboard-studio",
  "client_secret": "REPLACE_WITH_THE_UNPADDED_BASE64URL_SECRET",
  "team": "engineering",
  "principals": [
    {"subject": "cbb82aee-649c-43bc-a859-823f37866a31", "account": "alex"}
  ]
}
```

Use Manager's exact `audience` for `issuer`. Keep each local account unique. For [named roles](managed-authorization.md), repeat a subject only with a distinct role and account. A single-owner service accepts exactly one pair. Adding a grant without the mapping, or a mapping without a grant, gives no access.

## Configure each service

| Service and page | Directory containing the profile | Product configuration and scope |
| --- | --- | --- |
| Workboard, `/` | `--human-auth-dir` | Use `web --human-origin https://board.example.org` on loopback. Map an enabled human account with its local viewer, operator or account administration role. |
| Messaging private workspace, `/` | `privateWorkspace.directory` | Set `privateWorkspace.origin` to its HTTPS origin, configure its owner and allowed agents, and proxy to `workspace.sock`. Map only the configured owner. Leave `browserLogin` off and omit `managerLoginOrigin`. |
| Gateway, `/console` | Parent of `GATEWAY_OPERATOR_DB` | Set `GATEWAY_HTTPS_ORIGIN`, use the admin listener, and omit `GATEWAY_OPERATOR_SSO_CONFIG`. Map an enabled local viewer, operator or owner. Agent requests remain on their separate listener. |
| Model Router, `/dashboard` | `SOULSTEADS_ROUTER_DASHBOARD_STATE_DIR` | Set `SOULSTEADS_ROUTER_DASHBOARD_PORT` and `SOULSTEADS_ROUTER_DASHBOARD_ORIGIN`. Map only the enrolled named owner. Omit the legacy dashboard Manager launch setting. Keep inference credentials separate. |
| Forge, `/` | `FORGE_HOME` or `--home` | Set `SOULSTEADS_FORGE_HTTPS_ORIGIN`. Run the configured web service without enrollment. Map a configured actor from `config.json`. Workflow ownership, capabilities and allowed types still apply. |
| Skillstore, `/` | Registry root selected by `--store` | Set `SKILLSTORE_HTTPS_ORIGIN`. Use `serve --private-read` on loopback. Both Python and Rust require exactly one matching human grant in the access table. A missing or duplicate human grant denies access. |

Use a separate registration and profile for every installed instance, including two Skillstore servers. Keep the products' machine keys, API tokens, MCP endpoints and service sockets private. Restrict the TLS ingress to the intended browser surfaces. Machine protocols do not consume a Manager browser cookie. Give automated jobs dedicated identities and keep their credentials away from human users.

## Validate, revoke and recover

Start the product and confirm that it creates `manager-auth.required`. Select **Sign in with Agent Manager**. Confirm that Manager displays the expected destination. After approval, check an allowed action and a denied action. Open the second application. It should request approval without prompting for the Manager password again. Verify that product logout ends that product session and Manager logout denies the next protected request in every product.

Product grants last at most 15 minutes. A new approval can use the existing Manager session. Flows and product sessions are held in memory. A restart requires a fresh handoff. Use a single product process for each registration. Protect the state directory as a unit. A missing profile after cutover fails startup when the marker remains. Replacing or deleting the whole directory also removes this protection. Preserve the marker independently of a rotated secret mount.

To end all active sessions for one person, use [Sign out everywhere](team-access.md#revoke-and-review) in Manager. The person keeps their assignments and can sign in again. To remove access to one application, revoke its app grant in Manager and remove the local mapping. Review the local role before reassigning it. Restart the product after editing the profile.

During a Manager or database outage restore connectivity and retry. To deliberately return to local sign-in, stop the product, revoke its application grants, remove the registration and restart Manager. Verify local credentials, rotate recovery secrets and invalidate previous local sessions. Remove the profile and marker together under host administration, clear managed-only settings, restore the intended local login configuration and test privately before reopening ingress.

## Other Soulsteads components

Agent Home and Harness run in a local user or agent context. Computer's local viewer handoff is tied to its sandbox. Voice exposes an agent API and requires a trusted network or an authenticated upstream. ACP, Chat Connector and Forge plugins inherit the calling host's context. These components do not have separate human account dashboards in the reviewed sources. Manager does not secure direct access to their CLI, API, viewer or host filesystem. Keep those interfaces private, including when a managed dashboard calls them.

## Run the coordinated acceptance test

Use sibling source checkouts, the locked debug builds of the products above and Manager, and the Messaging `acp-fixture` binary. Build Skillstore in its `rust` directory. Install Node.js with Playwright, Chromium, OpenSSL and Python 3. Provide a disposable, initialized version 4 Manager profile with a test PostgreSQL database, a separate empty PostgreSQL database for Forge through `FORGE_TEST_DATABASE_URL`, and a private scratch parent through `TEST_HOME`. Set `CHROMIUM` to the installed executable.

Use a separate expected-input manifest supplied by the reviewer or by the prebuilt-artifact producer, not generated from the artifacts under test. The manifest is required before the profile is opened or any disposable services start:

```sh
node tests/managed-lineup.cjs "$TEST_PROFILE" --qualification-manifest="$EXPECTED_INPUTS"
```

Use schema version 1, an exact `revisions` map of selected repositories (40-character lowercase Git commits), and an exact `artifacts` map of selected prebuilt artifact SHA-256 values (64-character lowercase hex). Full lineup keys are:

- Revisions: manager, workboard, messaging, gateway, router, skillstore, forge.
- Artifacts: manager, workboard, messaging, acp-fixture, gateway, router, forge, skillstore-native, skillstore-python-src.

The Rust binaries and ACP fixture are hashed by file bytes. The Python fixture currently imports the checkout's `src` directory, not a built wheel. Its digest is SHA-256 of compact JSON containing a depth-first list of sorted directory entries as `[relative/path, sha256]` pairs, using slash separators. All regular files are included; non-regular entries are rejected. For smaller selections include only the selected repositories/artifacts; native Skillstore also needs the Python source because setup uses it. Specify the source revision and expected digest for any configured ACP fixture override. Uncommitted source changes, missing/malformed manifest fields, different selected revisions or different artifact bytes prevent startup.

The runner emits a content-free `lineup-input-observation` record with exact observed revisions, expected-matching digests and selected login/logout/browser/console options. It does not emit credential values, profile contents, or absolute paths. Retain the record with the run's final results, and independently verify how each input artifact was built; this preflight does not prove build provenance or immutable custody, does not verify browser ingress TLS, and does not replace product-specific tests or the shared Platform source provenance review. The browser still uses its existing fixture certificate exception. The missing-profile restart assertion remains Workboard-only.

The fixture captures its optional LDAPS and Forge database inputs in the parent only, removes those environment values before invoking Git metadata checks, and delays opening the disposable profile and importing the browser module until the receipt preflight succeeds. The Python source tree receipt is not an installed wheel receipt.

Add `--product-roles` to check the named role protocol on each selected product. The default run signs in with a PostgreSQL-backed password and checks the team member's own logout. Add `--totp` to enroll an authenticator and check verification before the first product approval. Add `--owner-signout` to have the owner sign the member out from another browser context and verify revocation across all dashboards. To repeat the browser run over LDAPS, use a new initialized test database with OpenLDAP configured and set `TEAM_LDAP_UUID` and `TEAM_LDAP_PASSWORD` for the disposable `ivy` account. Use another empty Forge database for each run.

The run creates test accounts and application grants and initializes Forge data. Discard both test databases afterwards. The browser uses a disposable certificate. Product backchannels validate it. The script tests local-login denial, mapped privileges, product logout and renewed consent, outages, global logout and Workboard loss of a required profile. For a smaller run, use `--board-only` or `--consoles=gateway,router,python,native` to select the additional dashboards. Run the [Manager API checks](team-access.md) separately against a fresh schema. Live Google and domain-controller checks require dedicated provider test accounts.
