# Share a widget report across machines

An independent publisher can serve a [version 1 snapshot](widgets.md#publish-independent-data)
to the Manager adapter over mutual TLS. The browser only talks to Manager.
This example grants access to one agent's [model spend](model-spend.md).
For Hermes or another publisher, change the exact route, report path and
registration together.

## On the report host

Use a private DNS name reachable from the adapter. The example uses
`reports` on port 8443. Limit access to the adapter host at the firewall.
Use a dedicated service account and a private directory mounted at
`/reports`. Give the publisher a writable directory and the HTTPS service
a read-only view so atomic updates become visible.

- Write the current snapshot to `/reports/spend.json`.
- Install a server certificate chain valid for the chosen DNS name as
  `/reports/server.crt` and its private key as `/reports/server.key`.
- Put the public client CA certificate in `/reports/manager-ca.pem`.
  Every client certificate from this CA grants read access to this report.
  Use a dedicated issuing CA and keep its signing key offline.

Review the [nginx example](../scripts/widgets/reports.nginx.conf).
Run it in a dedicated container or process with private temporary storage.
Adjust `server_name` for your DNS name. The example serves one fixed file
and requires a client certificate. From the Manager repository root run

```sh
nginx -c "$PWD/scripts/widgets/reports.nginx.conf" -g 'daemon off;'
```

## On the adapter host

Give the adapter account its own client certificate and matching unencrypted
key in one PEM file with mode 0600 inside a private directory. Keep the
server CA certificate on this host too. In the [adapter configuration](widgets.md),
register the remote report with an absolute `client_identity` path.
Use either this identity or a bearer key in `credential_env`. Remove any
local `path` for this source.

```json
{
  "id": "spend", "node": "east", "resource": "router", "agent": "atlas",
  "kind": "report", "view": "billing", "origin": "https://reports:8443",
  "ca_file": "/srv/manager/server-ca.pem",
  "client_identity": "/srv/manager/reports-client.pem"
}
```

Restart the adapter after changing the registration. It reads the PEM on
each request so you can rotate it atomically. The adapter checks the server
name and trust chain, then fetches `/v1/widgets/spend`. Confirm **Model spend**
shows the expected period and amount. A stopped server should show an
unavailable source. A stale snapshot or a different agent should be denied.
Check clock synchronization, file ownership, certificate validity and DNS
if the source stays unavailable. Test the example locally with the
[isolated network check](widget-verification.md#check-two-containers).
