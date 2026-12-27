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

In the console, choose the machine and product, inspect, edit values, review the proposed changes, and explicitly confirm. The five-minute review binds the exact settings, file identity, host policy and proposed changes. A change or replacement invalidates the review. On an unconfirmed outcome, inspect host state before another attempt. Manager does not restart services, automatically retry, or roll back changes. Keep a host-owned recovery copy according to the product's own instructions. The owner-private audit records attempts and outcomes without setting values.

The CLI uses the same protocol. Save a JSON array of typed changes in an owner-private file, then use `product-settings ROOT NODE PRODUCT inspect`, `preview REVISION CHANGES_FILE`, and `apply REVIEW CHANGES_FILE`. Apply requires the exact review and changes. `product-settings-audit ROOT` reads the audit. Vault-backed SSH requires the unlocked web console.
