# Integrate a product with Manager sign-in

Agent Manager is the human sign-in authority for managed installations. An unmanaged product keeps its existing accounts and login flow. The coordinated source builds cover Workboard, Messaging, Gateway, Model Router, Forge and both Skillstore servers. [Configure each managed product](managed-products.md).

## Deployment boundary

Use one private HTTPS Manager origin with a dedicated hostname, one identity database and one trust domain. Separate installations require separate databases, credentials and origins. An application instance enrolls with one exact HTTPS callback and a unique confidential client credential. A product backend stores its own client secret and opaque access tokens. It never receives Manager's browser session, user password, directory password, database login, owner key or Vault credentials.

The protocol uses an authorization code, S256 PKCE, per-client opaque credentials and online introspection. This is a specific Soulsteads integration contract. It does not provide general OpenID Connect discovery or ID tokens.

A managed product must persist its selected mode and issuer in protected local configuration. Disable ordinary local login, first-account setup, local password reset and any preexisting browser sessions at cutover. Validate outstanding connections and background work. Reject missing or invalid configuration and failed introspection. Never switch to local sign-in on an outage. Keep an explicit, host-administered recovery path separate from routine use. Unmanaged mode must keep working with Manager entirely absent.

## Register a confidential web application

1. [Configure team access](team-access.md) and set `SOULSTEADS_MANAGER_HTTPS_ORIGIN` to the exact Manager origin. Serve the product on a different hostname.
2. Generate a unique 32-byte random secret for each instance in a secret manager. Give the product its URL-safe text value. Put only the 64-character lowercase SHA-256 hex digest of the exact UTF-8 text in Manager's private `team-access.json`.
3. Add an `applications` array to the top-level profile, then restart Manager. Each entry needs a unique client ID and canonical callback. No wildcard, embedded credentials, query or fragment is accepted.

```json
{
  "applications": [
    {
      "client_id": "workboard-studio",
      "redirect_uri": "https://board.example.com/auth/manager/callback",
      "secret_sha256": "REPLACE_WITH_CLIENT_SECRET_DIGEST"
    }
  ]
}
```

4. In **Settings → Team access**, select the person, team and `app:workboard-studio`. Assign **Member**. Alternatively, use the CLI.

```bash
soulsteads-agent-manager team "$ROOT" grant "$ACCOUNT_ID" engineering member app:workboard-studio
```

For a client without a role catalog this grants product sign-in only. Clients with a catalog require [a named role](managed-authorization.md). A service Operator grant cannot issue a product login. One application instance belongs to a single team at a time. Provision separate instances for separate teams. A changed callback or secret digest requires reviewing and replacing affected grants.

## Implement the product adapter

### Start the browser flow

Create a unique, random state and PKCE verifier for every attempt. Store them server-side against a short-lived browser-bound transaction. Use 32 random bytes, encoded separately as unpadded base64url for each value. Use a Secure, HttpOnly, SameSite=Lax product cookie to bind the returning browser. Compute the unpadded base64url SHA-256 digest of the verifier for the challenge.

Redirect to the fixed Manager origin at `/team` with these URL-encoded query parameters.

| Parameter | Required value |
| --- | --- |
| `client_id` | Registered instance ID |
| `redirect_uri` | Exact registered callback |
| `response_type` | `code` |
| `code_challenge_method` | `S256` |
| `code_challenge` | PKCE challenge |
| `state` | Random browser-bound state |

Manager checks its current session, verifies any [enrolled sign-in methods](sign-in-security.md) during login and shows the product origin for explicit approval. A valid grant redirects to the registered callback with a single-use code and the original state. The code expires after 60 seconds. At the callback, reject missing, duplicate, expired or mismatched values. Consume the transaction once. Remove the query from browser history immediately and exclude callback parameters from request logs and referrers.

### Exchange and validate

Use direct, server-to-server HTTPS POST requests to Manager. Require verified TLS, disable redirects, use short timeouts and send `application/x-www-form-urlencoded` bodies. Include `client_id` and `client_secret` in each form. Do not send browser headers, cookies, an Authorization header or Manager credentials. Redact bodies in logging and tracing.

| Path | Additional form fields | Successful JSON result |
| --- | --- | --- |
| `/api/identity/token` | `grant_type=authorization_code`, `redirect_uri`, `code`, `code_verifier` | `access_token`, `token_type`, `expires_in` in seconds |
| `/api/identity/introspect` | `token`, optional `role_protocol=1` | `active` plus `iss`, `aud`, `sub`, `team`, `exp` for a live grant. A named grant also returns `product_role` and requires the protocol flag. |
| `/api/identity/workload` | `agent`, `fingerprint` | `id`, `iss`, `aud`, `team`, `kind`, `agent`, `fingerprint`, `routes` for a registered Gateway workload |
| `/api/identity/revoke` | `token` | Empty JSON object |

Keep the opaque access token in protected backend session storage. Limit the browser cookie to the product. Access lasts at most 15 minutes and cannot outlive the one-hour Manager session. There is no refresh token. Start another authorization flow when it expires.

Before opening a product session and on every protected request, introspect the token. Require HTTP 200, `active=true`, the pinned Manager audience as `iss`, the local client ID as `aud`, the configured team and an unexpired Unix timestamp. Bind the product principal to the immutable issuer, subject and team tuple. Refuse missing mappings. Never infer ownership from a username, email, team string, product name or request header. Apply product-local resource authorization before reading data, starting a job or dispatching a command. Recheck before committing sensitive changes.

Revoke the product access token on product logout and discard the local session. Manager logout, account suspension, password reset, role grants and revocations invalidate linked credentials. A disconnected product must stop accepting managed requests until it can check the grant again. Keep machine identities, agent workload keys, external credentials, budget checks and approvals under their existing policies.

## Roll out across the lineup

All six native products consume a pinned Platform component, `rust-managed-sign-in`. The Python Skillstore server implements the same protocol using its standard library. Use a different client ID and secret for each application instance. Qualify each new adopter with the same subject and a separately scoped grant. Allow teams to adopt one product at a time.

| Product | Keep under product authorization |
| --- | --- |
| Workboard | Workspace membership, task mutation and independent review |
| Messaging | Workspace and room access, private conversations and agent selection |
| Agent Home | Profile ownership, version history, export and recovery |
| Skillstore | Registry access, publishing and approval |
| Forge | Workflow changes, run triggers, schedules and secrets |
| Harness | Session ownership, execution and tool permissions |
| Model Router | Console administration, model policy, inference credentials and quotas |
| Agent Gateway | Operator authority, approvals, workload enrollment, mTLS and credential custody |
| Agent Computer and Voice | Human console access where applicable, machine control and media permissions |
| ACP, Chat Connector and Forge plugins | Use the host product's verified human context and separate workload credentials |

For each adapter, verify a clean unmanaged install, an explicit managed cutover, isolation between two products, denied local login while managed, revoked sessions, invalid callbacks, an unavailable Manager, and controlled recovery. Authenticate a real product's first test tenant before enabling that product for anyone else. The [Active Directory and Google providers](federated-login.md) use the same Manager subject mapping as password and OpenLDAP accounts.
