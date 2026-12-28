# Host-granted product settings

Manager can inspect and review a small set of non-secret settings on an enrolled local or restricted SSH machine. The product remains independently runnable. Install the matching Manager node helper on the host before using this feature; older helpers cannot process these requests. Manager never selects a host path from the browser.

The host owner adds a product grant to the node policy, naming an existing absolute physical owner-private file in an owner-private directory. For example, with a Router policy already in place:

```toml
[product_config.router]
path = "/home/example/.config/router/router.yaml"
inspect = true
edit = false
```

Use the host's actual path. Set `edit = true` only to permit reviewed edits. The node helper and target file must belong to the host owner. Directory ancestors must be trusted, and symlinks and hard links are refused. A grant covers one product and one file, and does not grant service control, shell access, or access to credentials. See Product settings in Manager for supported adapters; a product with no managed fields or no adapter continues to use its own setup tools. Gateway has no editable fields when no decision model is configured. Home can use its native Harness configuration only when that exact file has been intentionally granted. See [product configuration adapters](product-config-adapters.md) for product-specific documents and fields.

In the console, choose the machine and product, inspect, edit values, review the proposed changes, and explicitly confirm. The five-minute review binds the exact settings, file identity, host policy and proposed changes. A change or replacement invalidates the review. On an unconfirmed outcome, inspect host state before another attempt. Manager does not restart services, automatically retry, or roll back changes. After changing a Workboard or Skillstore listener, restart that product using its own service controls and update the machine's observation port and any application binding separately in Settings. The inventory port probe reports TCP connectivity; it does not establish application health. Keep a host-owned recovery copy according to the product's own instructions. The owner-private audit records attempts and outcomes without setting values.

## Prepare a Messaging settings grant on the owning host

If Messaging inspection is unavailable, first check the selected machine's
connection and Vault approval. A host that has not enrolled Messaging settings
also needs the existing product-settings grant. On that machine's own terminal,
use its Manager helper, node ID, existing private node policy and the actual
Workspace configuration file. For the standard prepared Workspace, that file
is `workspace.json` in the Workspace directory:

```sh
soulsteads-agent-manager check-policy MACHINE /absolute/private/node.toml \
  --messaging-settings-example "/absolute/private/workspace/workspace.json"
```

The check verifies that the policy and Workspace file are private physical
files, lists the supported Messaging field labels, and prints a copyable
`[product_config.messaging]` example with `inspect = true` and `edit = false`.
It does not show field values or credentials, write a policy, or grant access.
The output includes the host path and agent labels, so share it only as you
would share that local information. If Messaging is already enrolled, inspect
the existing grant instead of adding a duplicate.

Add the reviewed example to a private staged copy of the host's policy,
preserving its other entries. Set `edit = true` in that copy only if the host
owner permits reviewed changes. Run `check-policy MACHINE STAGED_POLICY` on
the host, review the staged file, and activate it using the existing host-owner
procedure. Select that machine and Messaging in **Product settings**, then
inspect again. The CLI sequence below can inspect, preview and apply the same
fields. If the file changes after a preview, inspect and review again; do not
replay the old review. For SSH machines, run the example command on the remote
host itself: the browser never selects or sends its configuration path.

The CLI uses the same protocol. Save a JSON array of typed changes in an owner-private file, then use `product-settings ROOT NODE PRODUCT inspect`, `preview REVISION CHANGES_FILE`, and `apply REVIEW CHANGES_FILE`. Apply requires the exact review and changes. `product-settings-audit ROOT` reads the audit. Vault-backed SSH requires the unlocked web console.

## Manager's own preferences

Choose **This Manager** and **Agent Manager** to review portable console preferences without enrolling a machine grant. Defaults are used without creating a preferences file; an approved change creates a private document under the Manager state directory. Inventory page size, automatic refresh (zero disables it), and compact inventory rows take effect in the console. The CLI target is `product-settings ROOT @manager manager`.

## Settings storage

The Settings storage panel can keep an approved snapshot in a local private SQLite store, or connect to a dedicated PostgreSQL database over verified TLS using an owner-provided password and trusted CA. A product-specific database role and a shared scope separate products and deployments. The review shows the values that will change locally and in the store. It never shares machine grants, paths, credentials, or other product data. Different installations join the same product and scope to share their portable fields; each host must still grant its own file access. Local edits are flagged for a reviewed sync. For conflicting edits, review either **Use stored copy** or **Publish local copy**. If the product's editable field list changes, restore the previous list or review a fresh local SQLite copy; this leaves any shared copy unchanged.

Storage and host file updates are separate operations. If a result is unconfirmed, inspect both the product settings and storage status before reviewing again. Neither action automatically retries or rolls back the other. SQLite and connection records live in the Manager's owner-private state directory; the Manager must be running to perform its own sync, while each product remains independently runnable.

In **Product settings**, choose a machine and product, select **Inspect**, then
open **Settings storage**. Choose **Connect PostgreSQL** to join a shared
scope or **Switch to SQLite** to keep settings locally. Check the destination
and changes before confirming. Each storage review lasts two minutes, belongs
to this session and works once on the selected machine and product. The
database password stays with this Manager. Vault-backed SSH requires the
unlocked browser console.

To configure Messaging over restricted SSH, substitute your Manager state
directory and enrolled machine name for `ROOT` and `NODE`.

```sh
soulsteads-agent-manager product-settings ROOT NODE messaging storage status
soulsteads-agent-manager product-settings ROOT NODE messaging storage postgres
soulsteads-agent-manager product-settings ROOT NODE messaging storage sync
soulsteads-agent-manager product-settings ROOT NODE messaging storage sqlite
```

The terminal shows the database role, asks for connection details and hides
the password. Check the machine, product, database and scope, then type
`yes` to apply or press Enter to cancel. Use `pull` or `publish` to review
a single direction when both copies changed the same field.

For scripts, use `--preview` or `--json` for a receipt and repeat the command
with `--confirm REVIEW`. The receipt binds the host revision and storage
plan. A mode-0600 connection profile can be passed with
`postgres --profile FILE --scope NAME` or supplied with `--profile-stdin`.
Keep passwords out of command arguments.

The optional `tests/workboard-live.py` fixture exercises an isolated Workboard listener end to end. Supply `MANAGER_BIN`, a current-source `WORKBOARD_BIN`, `NODE_PATH`, `CHROMIUM`, and a private `TMPDIR`; set `CHROMIUM_NO_SANDBOX=1` only when required by the test environment. The fixture uses temporary state and ports and never enables a user service. It verifies explicit enrollment, CLI and browser edits, the missing-grant message, a manual foreground restart, and TCP observation before and after updating the observation port.

`tests/messaging-settings-live.py` exercises the shared Messaging projection and changed-field recovery over a disposable restricted SSH helper. Supply `MANAGER_BIN`, `NODE_PATH`, `CHROMIUM`, and a private `TMPDIR`; an optional `TEST_PG_PROFILE` can point to a disposable PostgreSQL fixture to verify that a shared copy remains unchanged. The test uses synthetic private fields and does not require a running Messaging or Platform service.

`tests/messaging-grant-example.py` prepares a real Messaging v0.7 Workspace,
then checks missing-grant guidance and read-only recovery for local and
restricted loopback SSH machines at phone and desktop widths. Set
`MANAGER_BIN`, `MESSAGING_BIN`, `NODE_PATH`, `CHROMIUM`, and a private `TMPDIR`;
set `CHROMIUM_NO_SANDBOX=1` only if required. It also checks quoted paths,
redaction, stale-edit refusal and a fresh reviewed edit without a user service.
