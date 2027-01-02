# Connect Active Directory and Google to Agent Manager

Complete [team access setup](team-access.md) first. Add either provider or both to the owner-private `team-access.json` at the top level. Manager assigns each account one primary identity provider and an immutable ID. Users can [add a passkey or an authenticator app](sign-in-security.md) after signing in. An administrator explicitly associates a directory object or Google subject with an account and grants access. A directory grants roles only through [explicit group mappings](managed-authorization.md#assign-directory-groups). Email matching never creates a role.

## Upgrade an earlier team database

A fresh `team ROOT init` creates version 4. For version 1, 2 or 3, stop all Manager processes using the profile, back up the identity database and private Manager state and run this once with the new binary and the original profile.

```bash
soulsteads-agent-manager team "$ROOT" upgrade
soulsteads-agent-manager team "$ROOT" list
```

Confirm your account IDs and enabled flags. The upgrade preserves roles, bindings, products and audit history. All previous sessions, product codes and access tokens expire. A mismatched issuer, already upgraded schema or failed transaction leaves the store unchanged. To recover an earlier version, restore a consistent backup while stopped, invalidate sessions and use the corresponding binary.

## Active Directory over LDAPS

Use a certificate-validating domain controller with an exact DNS hostname and an LDAP search base for the people you manage. Set `upn_suffix` to the lowercase DNS suffix of the users' UPNs. For private PKI, add the issuing root as a JSON string in `ca_pem`.

```json
{
  "active_directory": {
    "url": "ldaps://dc1.example.org:636",
    "people_dn": "OU=People,DC=example,DC=org",
    "upn_suffix": "example.org"
  }
}
```

Ask your directory administrator for the user's objectGUID in canonical GUID format. Use the UPN prefix as the Manager username. For `alex@example.org`, provision the account with the following command.

```bash
soulsteads-agent-manager team "$ROOT" create alex --ad-object-guid "$OBJECT_GUID"
```

At sign-in, Manager binds with the submitted password as `alex@example.org`. It searches the configured subtree for that exact user principal name and requires one matching objectGUID. Allow users to read their UPN and objectGUID. Test the binding and search with an approved test user in your domain. There is no domain administrator password, group import or local password fallback. This mode requires LDAPS simple binds. Domains requiring a different authentication mechanism need a separate provider.

## Google OpenID Connect

Configure an OAuth web client in the Google Cloud project and restrict it to your intended users. Register exactly `https://manager.example.org/auth/google/callback` with your own Manager host. Use this same origin in `SOULSTEADS_MANAGER_HTTPS_ORIGIN`. Keep the client secret on the Manager host.

```json
{
  "google": {
    "client_id": "REPLACE.apps.googleusercontent.com",
    "client_secret": "REPLACE_WITH_PRIVATE_GOOGLE_SECRET",
    "hosted_domain": "example.org"
  }
}
```

Include `hosted_domain` to restrict access to one Google Workspace domain. Omit it to allow explicitly provisioned Google accounts without a domain restriction. Obtain the immutable Google OIDC `sub` from a verified identity record for your organization. Never substitute a display name or email address.

```bash
soulsteads-agent-manager team "$ROOT" create sam --google-subject "$GOOGLE_SUB"
```

Restart Manager after editing the profile. Grant a role under **Settings → Team access**. Visit `/team` and select **Sign in with Google**. Verify that only the assigned resources appear and that starting from a registered product returns to its approval screen. Also test a Google user without a binding.

The browser uses Google's account selector with the openid scope. Manager retains a five-minute browser-bound transaction, state, nonce and S256 PKCE verifier. The backend must reach Google's token endpoint and public signing keys over HTTPS. It validates the RS256 signature, issuer, audience, authorized party when present, nonce, token times, subject and optional hosted domain. Google tokens are discarded after sign-in. Products receive only their own opaque Manager credentials.

## Operational checks

Keep clocks synchronized. Exclude callback parameters, form bodies and session cookies from logs. Changing the configured directory endpoint, scope, CA, Google client ID or hosted domain invalidates team and linked product sessions on restart. Review profile changes with the service stopped and revoke sessions before reverting a profile. External providers are checked at sign-in. Disable a departing user's Manager account immediately to invalidate existing grants across products. Sign-out from Manager ends Manager and product sessions, while the separate Google browser session may remain active.
