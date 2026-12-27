# Product configuration files in Manager

Each settings grant points to a single existing file on the machine where the
product runs. Use the file selected by that product's installer, invocation, or
service definition. The same file and field rules apply when the node helper
runs locally or over an enrolled SSH connection. See
[host-granted product settings](product-settings.md) for the grant and review
steps.

| Product | File to enroll | Fields available in Manager |
| --- | --- | --- |
| Messaging | The JSON workspace manifest selected by Messaging | Message cooldown, tool message presentation and trace size, and attachment limits. Individual agent settings appear when the manifest provides them. |
| Model Router | The active Router YAML policy | Route health poll interval and route affinity lease. Use the standard YAML block mapping form with top-level integer fields. |
| Agent Harness | The agent's TOML profile passed to `--config` | Provider streaming and connection timeout, maximum model turns and tool calls, and the run deadline. |
| Agent Home with native Soulsteads Harness | The Home's `soulsteads-harness.toml` | The same provider and limits fields as Agent Harness. Agent Home leaves those operator-owned settings in place on configuration sync. |
| Agent Computer | The native version 1 settings JSON | Viewer refresh interval and local decision timeout. |
| Agent Forge | The Forge home's `config.json` | Database connection pool and timeout, DBOS worker and model concurrency. Server model concurrency must fit within overall model concurrency. |
| Agent Gateway | The Gateway `gateway.json` policy | Decision model timeout when a decision model is configured. |
| Agent Workboard | The selected `--web-settings` JSON | Loopback web port. |
| Agent Skillstore | The selected native `--web-settings` JSON | Loopback web port. |
| ACP network server | The server JSON selected by `soulsteads-acp serve --config` | Network listener port. The bind address and client trust settings stay under the server operator's control. |

Use each product's own setup tools for credentials, provider addresses, service
identities, access policy, and persistent data paths. For an Agent Home using
Codex, Pi, Claude Code or OpenCode, use Agent Home's native settings interface
with the matching runtime selection.

## Enroll a Home that uses Soulsteads Harness

For a Home created with `soulsteads create NAME --runtime soulsteads`, first
check that it runs independently using its native Harness profile. Grant its
operator-owned TOML file by its absolute host path.

```toml
[product_config.home]
path = "/home/example/agents/project/soulsteads-harness.toml"
inspect = true
edit = true
```

Start a new Harness process to load the saved values. The Home's
`soulsteads.json` selects the runtime and records which native fields are
managed by Home.

## Enroll a Workboard or Skillstore web port

Use a product version that supports `--web-settings`. Install or update the
product's service definition so its invocation reads the file. The port value
is specific to that machine and service.

```json
{"schema_version":1,"product":"workboard","listen_port":7878}
```

```sh
soulsteads-workboard service install --user --dry-run \
  --web-settings /home/example/.soulsteads/workboard/web-settings.json
```

```json
{"schema_version":1,"product":"skillstore","listen_port":8765}
```

```sh
soulsteads-skillstore --store /home/example/registry service install --user \
  --dry-run --web-settings /home/example/.soulsteads/skillstore/web-settings.json
```

Review the service definition and activate it with the product's normal service
procedure. The settings mode binds the IPv4 loopback address and accepts ports
from 1024 through 65535. To use it in Manager, grant the exact path using
`product_config.workboard` or `product_config.skillstore` in the node policy.
After changing a port, restart the service and update any enrolled health port,
reverse proxy, or clients that refer to the prior port.
