# Build a dashboard across machines

Open **Dashboard** after signing in. Select **All machines**, a workspace
(the machine group in your fleet), a machine or a logical agent. **Edit layout**
reveals move, width and removal buttons. You can tab to each button and press
Enter. Use **Add widget** to bring a card back. A narrow screen follows the
saved order.

Manager stores widget names, widths and order in this browser for each scope.
Anyone sharing that browser profile can see the names of saved scopes. Chat
text, images, memory queries and service credentials stay out of layout
storage. Closing a private panel, leaving Dashboard, signing out or changing
scope discards its contents, including any unsent draft.

**Fleet health**, **Network topology**, **Software and capabilities** and
**Activity feed** can use an existing inventory and action history alone.
Topology groups configured agent IDs across reporting machines. **Restart
impact** lists agents sharing a resource without running any service command.
An offline machine has unknown dependencies. TCP observations indicate
reachability. They cannot establish that an agent sent traffic. A timed
Manager read includes adapter processing and any wait for the source.

[Connect applications](operations.md#connect-native-applications) to enable
full-app links. Those destinations must be reachable from your browser. Keep
the standard web UIs in their own tabs. Only configure embedding for a
dedicated view that allows your Manager origin. A user must open it explicitly.

## Connect a Workspace chat

Run the optional Python 3 adapter from this source checkout on the Manager
host as the same OS user. It is a foreground process and requires no Python
packages. The installer does not start or configure it.

1. Identify the exact machine, resource and agent from Manager inventory.
   For example, machine `east` might have this entry in its node policy.

   ```toml
   [[resource]]
   id = "chat"
   kind = "messaging"
   port = 8123
   agents = ["atlas"]
   ```

2. Give the appropriate Manager owner access to a private Workspace integration
   key through your service environment as `WORKSPACE_KEY`. Enable Workspace
   key login. The adapter signs in to Workspace itself. Use a dedicated
   deployment or account if the key grants broader access than intended.
   Every signed-in owner of this Manager can use all registered sources.
   Layout scopes are filters, never permission boundaries. The Dashboard pauses actions while fleet or app status is unresolved; registration grants remain separate.

3. Create a new private file outside the checkout, for example
   `$HOME/.config/manager-widgets.json`, with mode 0600. Replace the sample
   identifiers, origin and target. The target is Workspace's own agent ID.
   Use the same ID in the app's `chat_agents` map for direct chat links with a compatible Messaging build containing [#407](https://github.com/soulsteads/soulsteads-agent-messaging/pull/407). Messaging v0.9.1 requires opening Workspace instead.

   ```json
   {
     "version": 1,
     "sources": [{
       "id": "atlas-chat",
       "label": "Build chat",
       "node": "east",
       "resource": "chat",
       "agent": "atlas",
       "kind": "messaging",
       "target": "build",
       "origin": "https://chat.example.org",
       "credential_env": "WORKSPACE_KEY",
       "send": false
     }]
   }
   ```

4. Check the configuration, then start the adapter. Set `state` to
   `$HOME/manager-state` instead for the manual setup. The state directory
   must belong to you and have mode 0700.

   ```sh
   state="$HOME/.soulsteads/manager"
   config="$HOME/.config/manager-widgets.json"
   python3 -B scripts/widgets/serve.py "$state" "$config" --check
   python3 -B scripts/widgets/serve.py "$state" "$config"
   ```

   The first command checks the declaration offline. The second listens on
   `widgets.sock` inside the private state directory. It has no network
   listener. Use Ctrl+C to stop it. Restart it after configuration or key
   changes. Restarting invalidates every previous binding. If a crash left
   the socket file behind, first confirm the old process is gone.

5. Refresh Manager. In **Mini chat**, check the selected provider, machine,
   agent and target, then choose **Open conversation**. Expect up to ten
   recent turns. To grant text sending, explicitly change `send` to `true`
   and restart the adapter. Refresh and reopen the conversation.

During an inventory refresh, chat drafts remain in the tab and actions pause. Check the conversation after the source is confirmed. A send with an unresolved acknowledgement remains unconfirmed even if the same source reconnects. The adapter checks the current conversation and revision before sending.
Workspace checks the revision at admission. If an acknowledgement is lost,
Manager keeps the draft in memory and does not retry. Use **Check conversation**
and verify the transcript before sending again. If the registration disappears,
copy the draft before closing the panel and verify delivery in Workspace.

## Monitor replies and ACP capabilities

With a Messaging build containing the delivery endpoint from
[#407](https://github.com/soulsteads/soulsteads-agent-messaging/pull/407),
add a separate registration to the same `sources` list. It can stand alone
without Mini chat.

```json
{
  "id": "build-delivery", "kind": "messaging", "view": "delivery",
  "node": "east", "resource": "chat", "agent": "atlas", "target": "build",
  "origin": "https://chat.example.org", "credential_env": "WORKSPACE_KEY"
}
```

Restart the adapter and add **Channel delivery**. This source reads only
the per-agent summary. It cannot send a message or retrieve a transcript
through the widget. The underlying Workspace key still has its normal
privileges. Older Messaging builds show this source as unavailable.

The Workspace row covers the current chat's latest 24 turns. Channel
counters start when the agent's bridge starts. Each accepted reply means
the connector reported success for the final text. A send error can leave
delivery uncertain. Check the channel before retrying. Connection state is
separate. The ACP row appears only when the current attached session can
report advertised features. Load and resume are separate capabilities.

## Choose data sources

Add entries to `sources` with distinct IDs. Each binds a single `node` and
`resource`. Include the logical `agent` for every kind except the
machine-wide `manager` catalog. The native kind must match inventory. Map
`target` to a product identity when it differs. App links come from Manager's
own registry. HTTP sources use an origin without a path, credentials, query or
fragment. Use HTTPS with a trusted certificate across machines, optionally
with a PEM `ca_file`. Plain HTTP is limited to loopback. The adapter never
follows redirects. Except for Messaging, `credential_env` names a bearer key.
Use the least privileged product credential available. Computer and Router
may require keys with powers beyond what their widgets expose.

| Kind | What to configure and expect |
| --- | --- |
| `workboard` | Set `project`, `origin` and a dashboard viewer key. The board filters by project and assignee, groups by state, shows blockers and optional `metadata.due_at`, and links to the issue. Metrics reflect the current snapshot. |
| `harness` | Set absolute paths for `binary`, `home` and `config` on the adapter host. The agent ID must match. Use a dedicated observer config with the same workspace and literal provider URL. The CLI receives only HOME and PATH. Work, history and seven-day usage come from read-only commands. Live work metadata requires a compatible Harness build containing [#267](https://github.com/soulsteads/soulsteads-agent-harness/pull/267); older builds may report it as Unknown. Tool success uses all recorded attempts. With Harness [#267](https://github.com/soulsteads/soulsteads-agent-harness/pull/267) and `approval_waits = true` in `[observation]`, the card shows measured waits, recorded requests, their observed total and the longest measured wait. An incomplete sample has gaps. The optional context estimate previews a one-byte input for the first session. Live writers can prevent that estimate. |
| `gateway` | Use an operator with console inventory access. A view-only account can receive empty lists. Manager shows pending decisions and expiring grants without grant keys. Expired, approved and stale-policy requests drop out. Open Gateway to check current scope and decide. Harness waits, open chat review counts and reporting integrations can also appear here. |
| `router` | Give status access. Router-wide counters cover process lifetime. Route attempts cover five minutes. Probe latency, latest request usage and sampled queue and generation rates have separate labels. Shared request IDs are projected once per response. Enable `audit` with `true` to read the protected `/metrics` endpoint. Mean duration and reported token totals cover final request observations since startup. Check the sample counts and dropped observations for gaps. Add [Model spend](model-spend.md) for receipt coverage and charges by period. |
| `forge` | Use a reader credential. Optionally restrict to one `work_id`. Approval inbox matches the latest 100 pending requests to active runs in the 20 most recent results for this scope. It shows titles, owners, steps, IDs and any expiry. Keep sensitive data out of approval titles. Make decisions in Forge. Inspect a recent run to see step status and artifact references when returned. No workflow execution, raw outputs, downloads or retries. Register the Forge dashboard as an app on the same resource. **Open run in Forge** takes you to the original run and its output under your Forge permissions. |
| `computer` | Configure the browser viewer origin and key. Start and stop a read-only PNG preview of the active tab. An idle browser stops polling. Start a browser in Computer before reconnecting. The adapter accepts no keyboard, pointer or control operation. Register the viewer as the resource’s app. **Open Computer for control** stops the preview and opens the viewer in a new tab. Enter the viewer key there, choose **Take control**, then **Return to agent** when done. Closing the viewer keeps the agent paused. The viewer must be reachable from your browser. A loopback URL on a remote host requires a separately configured private connection. |
| `hindsight` | Bind one `bank` and label its sharing `scope`. Only a submitted search calls recall. Optionally enable `"browse": true` for **Recent memories**. Clicking it requests up to ten valid facts, source IDs and bank statistics. Scope text is descriptive. Enforce bank permissions at the provider. |
| `memory` | Use an independent provider accepting a POST with `query` at `/v1/widgets/<id>/search`. Return version 1, the mapped agent, optional `index` status and up to 20 items with title, source and detail. |
| `home` | Set `path` to an absolute Home directory. The manifest name must match the target. Display runtime, schema and file presence without reading the contents of instructions or memories. |
| `skillstore` | Use a registry URL as `origin`. Reviewed versions come from `list_skills`. An optional `installed` map of skill names to versions enables comparison with an operator-supplied inventory. |
| `manager` | Connect the machine-wide [suite and Platform inventory](#compare-a-suite-catalog-with-local-receipts). |
| `report` | Connect a local exporter or private HTTPS service as described below. |

For example, use these entries for two independent services.

```json
[
  {
    "id": "board", "node": "west", "resource": "work", "agent": "atlas",
    "kind": "workboard", "project": "AG", "origin": "https://work.example.org",
    "credential_env": "WORKBOARD_VIEWER"
  },
  {
    "id": "runtime", "node": "east", "resource": "runner", "agent": "atlas",
    "kind": "harness", "binary": "/opt/bin/soulsteads-harness",
    "home": "/srv/atlas/data", "config": "/srv/atlas/observer.toml"
  }
]
```

## Compare a suite catalog with local receipts

Add **Software and capabilities** in the fleet, workspace or machine view.
An enrolled Manager port probe has no agent bindings, so its machine
catalog disappears when you select an agent.

```json
{
  "id": "east-releases", "kind": "manager", "node": "east",
  "resource": "console", "path": "/srv/soulsteads/data/install-channels.json",
  "checkouts": {"manager": "/srv/soulsteads-agent-manager"},
  "receipts": {"gateway": "/srv/installed/soulsteads-agent-gateway-v0.2.0/install-receipt.json"}
}
```

Use the suite's `data/install-channels.json` and optional local maps keyed by
its selectors. Supply paths on the adapter host for the machine being reported.
A receipt identifies the recorded install version. It does not establish which
process is running. **Different pin** can mean a newer or older version.
The suite pin is a release snapshot and can differ from upstream releases.
For configured source checkouts the adapter checks the lengths and SHA-256
digests of bundled Platform files against their local manifest. Use this to
identify file drift. It does not prove runtime compatibility or authenticate
the source checkout. These checks perform no installation or network lookup.

## Connect Hermes directly

Use the interpreter from an existing Hermes installation with the read-only
persistence API, tested with Hermes v1.1.2. Run this on the profile owner’s
machine. Supply an existing profile directory and a dedicated output file
outside it. The example publishes every 30 seconds. Omit `--interval 30`
for a single snapshot.

```sh
reports="$HOME/.local/state/manager-reports"
mkdir -p -m 700 "$reports"
"$HOME/.hermes/hermes-agent/venv/bin/python" -I -B scripts/widgets/hermes_report.py \
  "$HOME/.hermes/profiles/builder" builder "$reports/builder.json" --interval 30
```

Adjust the interpreter and profile paths to match your installation. Register
a `report` as shown below, setting its `path` to the absolute destination.
For another machine, publish the JSON through your authenticated HTTPS
service or transfer it atomically into a private directory. Only the exporter
needs Hermes. Neither process needs Soulsteads Harness.

The report includes the most recent 20 visible sessions, start and end
events, unread status, model, message and tool counts, request and token
usage and billed or estimated costs where available. **Open** means the
session has no recorded end. It does not establish that a worker is running.
The exporter disables previews and excludes prompts, messages, working
directories and tool arguments. Session IDs and model names remain visible
to Manager owners. Use a separate profile for each authorization boundary.
Stop the exporter with Ctrl+C. An unchanged report expires after two minutes.

## Measure Linux service resources

Run this optional publisher on each host with cgroup v2. Choose disjoint
groups dedicated to the services you want to attribute to one agent.
For user services, `systemctl --user show --property=ControlGroup --value UNIT`
reports the path relative to `/sys/fs/cgroup`. Confirm each result is nonempty
and belongs to the intended unit. Substitute your actual paths below.

```sh
reports="$HOME/.local/state/manager-reports"
mkdir -p -m 700 "$reports"
python3 -B scripts/widgets/resource_report.py builder "$reports/resources.json" \
  runner=/sys/fs/cgroup/agents.slice/builder.service \
  chat=/sys/fs/cgroup/agents.slice/builder-chat.service --interval 15
```

The first snapshot arrives after one interval. Add `--once` for a single
interval. Register the output like the report below with a distinct ID,
`"target": "builder"`, `"view": "performance"` and the absolute file path.
Use authenticated HTTPS or private atomic file transfer between machines.
Add **Performance** to see the sampling period and each service's CPU
usage in average cores, current memory in MiB and task count including
threads. Reports from different hosts stay separate.

The publisher rejects parent and child groups together. If a service is
missing, its totals become unknown. A restart or a counter reset makes CPU
unknown until a new interval is available. A shared group includes every
workload inside it. Never assign the whole host to a single agent unless it
is truly dedicated. Reports contain the labels you choose and omit group
paths and process command lines.

## Publish independent data

An independent runtime can publish a small JSON snapshot
without a Manager library. Use `kind` set to `report` with an absolute `path`
to a trusted local JSON file, or provide an HTTPS `origin` and `credential_env`
for GET `/v1/widgets/<id>`. A [client certificate](report-sharing.md) also works
for HTTPS reports. Bind it to the matching enrolled resource. An
example registration follows.

```json
{
  "id": "external", "node": "west", "resource": "hermes", "agent": "atlas",
  "target": "builder", "kind": "report", "view": "sessions",
  "path": "/srv/reports/builder.json"
}
```

Choose a view from `sessions`, `tasks`, `metrics`, `reviews`, `workflows`,
`network`, `activity`, `performance`, `delivery`, `billing` or `catalog`.
The billing view reads only metrics and the period when its card is present. Use the same format for
Connector delivery health, ACP capabilities, runtime compatibility, measured
network activity and costs. These values require a
publisher. No exporter is installed automatically.

The following command prints a valid sample. Replace the sample with
actual measurements, update it at least once a minute and publish files
atomically. The adapter rejects a mismatched agent, timestamps more than
30 seconds ahead or snapshots over two minutes old.

```sh
python3 - <<'PY'
import json, time
now = int(time.time() * 1000)
print(json.dumps({
    "version": 1, "agent": "builder", "observed": now,
    "period": "Last hour", "metrics": {"Runs": 4},
    "items": [{"title": "Build", "state": "running", "detail": "Step 2"}],
    "events": [{"id": "event-92", "at": now, "session": "build-8", "title": "Build started"}],
    "reviews": [{"title": "Publish", "state": "pending", "expires": now + 60000}]
}))
PY
```

Times use Unix milliseconds. Use stable event IDs within a source and
shared task or session IDs only where correlation is intentional. Activity
shows the latest 50 events. Select a related task or session to filter.
The publisher must redact sensitive text, expire superseded requests and
deduplicate any billing totals. Manager keeps totals from separate sources
separate. No arbitrary provider code, actions or URLs run in the browser.

## Check a connection

If you see inventory only, confirm the state directory and socket owner,
then refresh. Check the exact node, resource, kind and agent, including
case. Verify each remote service from the adapter host and each app URL
from the browser. Read failures clear the affected data. Unavailable and
unknown values are not zeroes. Stop the adapter to return to inventory only.

Run `python3 -B tests/test_widgets.py` for offline checks. The Linux Chromium
test `node --test tests/dashboard.cjs` uses the same `CHROMIUM`, `NODE_PATH`
and `MANAGER_BIN` settings as the Agents suite. To exercise disposable real
products too, set absolute paths for `WORKBOARD_BIN`, `HARNESS_BIN`,
`MESSAGING_BIN` and Messaging's `ACP_BIN` test fixture. Add `HERMES_PYTHON`
to create and display an isolated Hermes session. The test never requires a production key or a real model.

For a loopback-only SSH check, follow the prerequisites in
`tests/ssh_fleet.py` and set `DASHBOARD_NODE_BIN` to the absolute Node.js
executable along with `CHROMIUM` and `NODE_PATH`. The fixture verifies the
independent report against remote inventory, then stops SSH and checks
that the local resource remains visible and the remote links become unknown.

For the optional product checks, see [Verify live widget sources](widget-verification.md).
