# Protect your Manager sign-in

You can add an authenticator app, a passkey or both to your own Agent Manager account. Enrollment is optional. With both enabled, you can choose either method at verification. Keep a second method available in case you lose a device.

| Account | How to sign in after enrollment |
| --- | --- |
| Manager owner or local team account | Enter your username and select **Sign in with a passkey**, or enter your password and complete verification with an enrolled method. |
| OpenLDAP or Active Directory | Enter your directory username and password, then verify with an enrolled method. |
| Google | Select **Sign in with Google**, complete Google sign-in, then verify with an enrolled method. |

Manager verifies a team user before allowing a managed product sign-in. A user with an active Manager session can continue to another assigned product without repeating verification. Each product still requires approval and enforces its existing permissions. Standalone products retain their own sign-in settings. The owner can use these methods even without PostgreSQL.

## Before you begin

- For an existing version 1 or 2 team database, [upgrade to version 3](federated-login.md#upgrade-an-earlier-team-database) before starting this build. A new team database uses version 3 automatically.
- For passkeys, use a stable DNS hostname with a [trusted HTTPS reverse proxy](service.md#private-https-reverse-proxy) and configure `SOULSTEADS_MANAGER_HTTPS_ORIGIN`. Use a recent browser with WebAuthn JSON support and a device that supports a PIN or biometrics. A passkey is tied to the Manager hostname. Enroll another method before changing it.
- On a direct loopback connection, use an authenticator app. Keep the Manager host and phone clocks synchronized. If your account only has a passkey, use the configured HTTPS address to sign in.

## Add a method

1. Sign in to Manager. As the owner, open **Settings**. As a team member, open **My resources** at `/team`.
2. Under **Sign-in security**, select **Manage sign-in methods**. To make changes, sign in within the previous five minutes. If your session is older, sign out and sign back in.
3. Choose a method.
   - **Authenticator app** — Select **Set up authenticator**. Scan the QR code in your app or expand **Enter setup key manually**. Enter the six-digit code and select **Enable authenticator**. Wait for the next code before signing in again.
   - **Passkey** — Give it a recognizable name, select **Add passkey** and verify on your device. You can add up to eight passkeys.
4. Sign in again and check the enrolled methods. To add a backup method, repeat the steps.

Setup and sign-in challenges expire in two minutes and allow one attempt. A restart cancels pending challenges. If setup fails, start again and discard any incomplete entry in your authenticator app. A code is valid for one use. Manager accepts the current 30-second interval or either adjacent interval, provided it is newer than the last accepted interval.

Use **Remove authenticator** or **Remove passkey** to remove a method. Any successful change ends the account's Manager sessions and revokes linked product codes and tokens. Removing the last method restores the original sign-in requirements. A password change keeps enrolled methods.

## Check status and recover a lost device

Owners can check team enrollment under **Settings → Team access → Accounts and sign-in access**. From a trusted terminal on the Manager host, use the private state directory for your installation. The default is shown below.

```bash
ROOT="$HOME/.soulsteads/manager"
soulsteads-agent-manager owner-factors "$ROOT"
soulsteads-agent-manager team "$ROOT" list
```

The commands report whether TOTP is enabled and the number of passkeys. The team command requires a configured team database.

If all methods are lost, verify the person's identity independently. Run only the applicable reset command as the OS user that owns the private Manager directory. For a team account, replace `alex` with its username.

```bash
soulsteads-agent-manager team "$ROOT" reset-factors alex
```

For the Manager owner account, run the following command instead.

```bash
soulsteads-agent-manager owner-factors "$ROOT" --reset
```

A reset clears all methods for that account and ends its sessions. The original password or identity provider is still required. Enroll replacement methods immediately. Team changes and recovery appear in `soulsteads-agent-manager team "$ROOT" audit`.

## Protect the installation

Manager generates QR codes locally. Treat the QR code and setup key as secrets. Keep request and response bodies out of logs. Manager encrypts TOTP seeds with a private `authenticator.key` in the state directory. Back up this file securely and separately from the identity database and owner account backups. Restore the matching key before starting Manager after a move. Without it, existing TOTP codes cannot be verified. Passkey private keys remain with the authenticator.

Keep the Manager directory private (0700) and key files owner-only (0600). The trusted host API key, host recovery commands and Vault have independent access controls. These sign-in methods protect human Manager accounts. Never give agents the host key or an authenticator setup key.

## Test on a disposable installation

Use a debug build, Node.js, Playwright, Chromium and OpenSSL. The browser test creates a temporary owner and an HTTPS proxy on loopback. For team coverage, supply an empty test database profile as described in [team access](team-access.md#prepare-postgresql). The test creates accounts and grants. Use only disposable databases.

```bash
cargo build --locked
export CHROMIUM=/usr/bin/chromium
node tests/factors.cjs target/debug/soulsteads-agent-manager
node tests/factors.cjs target/debug/soulsteads-agent-manager "$TEST_PROFILE"
```

To rerun with the same disposable schema, append `--initialized`. Set `TEAM_LDAP_UUID` and `TEAM_LDAP_PASSWORD` for the disposable OpenLDAP user `ivy` to check that a registered passkey still requires directory sign-in.

For upgrade coverage, install the Node `pg` package in your test environment and supply two additional empty profiles. The test prepares the earlier schemas and verifies that grants survive and sessions expire.

```bash
node tests/factor-upgrade.cjs target/debug/soulsteads-agent-manager "$V1_PROFILE" "$V2_PROFILE"
```
