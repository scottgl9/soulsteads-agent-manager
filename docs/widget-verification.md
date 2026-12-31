# Verify live widget sources

Run from a Manager checkout with Python 3.11 or newer and OpenSSL. The
tests launch disposable local services using the binaries you choose.
They create their own keys, databases and profile data. They do not need
production credentials. Each product test skips when its inputs are absent.

```sh
python3 -B tests/test_widgets.py
python3 -B tests/test_widget_products.py -v
```

The first suite runs offline. The second starts a temporary HTTPS server
and checks that an untrusted certificate fails, a trusted private CA works
and the adapter refuses a redirect. Set the following environment variables
to absolute paths to include each additional test.

| Test | Inputs | Expected observation |
| --- | --- | --- |
| Gateway | `GATEWAY_BIN` for `soulsteads-agent-gateway` | A workload request stops at approval. Manager sees the pending route and workload grant expiration without request contents or keys. |
| Model Router | `ROUTER_BIN` for `soulsteads-router` | One local request matches the status counter and the synthetic model’s usage receipt. |
| Agent Home | `SOULSTEADS_BIN` for the Home CLI | A new offline Home reports its name and runtime. |
| Skillstore | `SKILLSTORE_BIN` for the native registry CLI | A private registry publishes a reviewed test skill and reports its version. |
| Agent Computer | `COMPUTER_BIN` for `agent-computer` and `COMPUTER_FIXTURE` for Computer's `tests/fake-chromium.py` | The MCP process starts its real HTTP viewer. The test supplies a local container command fixture and synthetic browser frames. Idle and active states stay distinct. Set `CHROMIUM` and `NODE_PATH` for Playwright to verify separate viewer login, take control, reconnect while paused and return to agent. |
| Forge | `FORGE_BIN` for `soulsteads-forge` and `PG_BIN` | An echo workflow finishes. A second workflow waits for approval and is cancelled in Forge. Its request disappears from the inbox. Inspecting either run keeps results private and creates no additional runs. |
| Hindsight | `HINDSIGHT_BIN` for `hindsight-api` from `hindsight-api-slim==1.4.1` and `PG_BIN` | Two banks receive distinct test data. Browse and recall return only the selected bank. Uses a synthetic local TEI embedding endpoint with the LLM disabled. |
| Hermes | `HERMES_PYTHON` for the Hermes v1.1.2 Python environment | A disposable profile creates a session using the Hermes store. Its read-only report shows usage and omits the private prompt and working directory. |
| Linux resources | `WIDGET_CGROUP` pointing to a readable cgroup v2 directory with CPU and memory accounting | A one-second report passes through the adapter with numeric usage and no group paths. |
| Suite | `SUITE_CHANNELS` for the suite's `data/install-channels.json` | Manager's local Platform files match its component manifest. The release pin and installation status stay separate. |

`PG_BIN` points to a PostgreSQL binary directory containing `initdb` and
`postgres`. Run as a regular OS user. The tests create a separate cluster
per service, restrict it to loopback and remove it after use. Hindsight
also needs pgvector and pg_trgm. The tested setup used PostgreSQL 16.2
and pgvector 0.8.1. To check one service, append its test name, for
example `Products.test_forge`.

These tests cover the [adapter and product interfaces](widgets.md).
The [Chromium and SSH fixtures](widgets.md) cover the browser and
disconnected inventory. With the matching Messaging build, the connected
dashboard test checks a completed Workspace turn and the ACP echo backend's
advertised load capability. Set `WIDGET_CGROUP` for a live Performance card.
A physical network deployment still needs its own checks for DNS, HTTPS,
SSH host pins and each service's permissions.
