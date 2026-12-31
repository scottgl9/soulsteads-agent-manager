"use strict";
// Each open view owns its polling and private content. Only layout IDs and sizes
// are saved. Switching scopes destroys private panels and cancels late renders.
window.ManagerDashboard = function ({api, el, box, btn, badge, text, names, agentIds,
    observations, agentApps, chatLink, launch, bindingKey, inspectAgent, navigate, softwareCatalog}) {
  const titles = {
    fleet: "Fleet health", apps: "Applications", chat: "Mini chat", tasks: "Workboard",
    sessions: "Runtime sessions", reviews: "Approval inbox", metrics: "Model Router",
    network: "Network topology", workflows: "Forge workflows", preview: "Computer preview",
    activity: "Activity feed", performance: "Performance", knowledge: "Memory search",
    catalog: "Software and capabilities", delivery: "Channel delivery", billing: "Model spend"
  };
  const defaults = ["fleet", "apps", "chat", "tasks", "sessions", "reviews", "network", "activity"];
  const privateViews = new Set(["chat", "preview", "knowledge"]);
  const prefix = "soulsteads.dashboard.v1.";
  const memory = new Map();
  const catalog = new Map(), cards = new Map(), readings = new Map(), pending = new Set();
  let scope = "fleet", groupFilter, inspection, snapshot, root, picker, add, hint, grid, edit, layout, timer, expiry;
  let epoch = 0, editing = false, connecting = false, manifestAt = 0;
  let inventoryGeneration = 0, inventoryPaused = true;
  const inventoryWaiting = () => snapshot?.loading.has("fleet") || snapshot?.loading.has("apps") || snapshot?.vaultFleetPending;
  const inventoryReady = () => Boolean(snapshot?.available.fleet && snapshot.available.apps && !inventoryWaiting());
  const sourceReady = () => inventoryReady() && manifestAt !== 0;
  let machines = [], rows = [], eligible = [], participants = [];
  const stamp = ms => ms ? new Date(ms).toLocaleString() : "Unknown";
  const heading = value => el("strong", value);
  const ctl = (title, run) => {
    const button = btn(title, run);
    button.type = "button";
    return button;
  };
  const select = name => {
    const input = el("select");
    input.setAttribute("aria-label", name);
    return input;
  };
  function options(input, values) {
    const old = input.value;
    input.replaceChildren(...values.map(([key, label]) => new Option(label, key)));
    if (values.some(([key]) => key === old)) input.value = old;
  }
  function save() {
    memory.set(scope, layout);
    try { localStorage.setItem(prefix + scope, JSON.stringify(layout)); }
    catch { hint.textContent = "Local storage unavailable. Layout kept in this tab."; }
  }
  function load() {
    let value = memory.get(scope);
    if (!value) {
      try { value = JSON.parse(localStorage.getItem(prefix + scope)); } catch {}
    }
    if (Array.isArray(value) && new Set(value.map(v => v?.id)).size === value.length &&
        value.every(v => v && Object.hasOwn(titles, v.id) && typeof v.wide === "boolean"))
      return value;
    return defaults.map(id => ({id, wide: id === "network"}));
  }
  function current(id) { return cards.get(id)?.body; }
  function move(index, offset) {
    const [entry] = layout.splice(index, 1);
    layout.splice(index + offset, 0, entry);
    arrange(entry.id);
  }
  function arrange(focus, persist = true) {
    const remaining = Object.entries(titles).filter(([id]) => !layout.some(v => v.id === id));
    options(add, remaining);
    add.disabled = !remaining.length;
    add.nextElementSibling.disabled = !remaining.length;
    for (const [index, entry] of layout.entries()) {
      const {id} = entry;
      if (!cards.has(id)) {
        const title = el("h2", titles[id]);
        title.id = "widget-" + id;
        const actions = box("row widget-actions");
        const body = box("widget-body");
        const card = el("section", null, "widget");
        card.setAttribute("aria-labelledby", title.id);
        card.append(box("widget-head", title, actions), body);
        cards.set(id, {card, body, actions, title});
        if (privateViews.has(id)) setupPrivate(id);
      }
      const {card, actions, title} = cards.get(id);
      card.classList.toggle("wide", entry.wide);
      actions.hidden = !editing;
      actions.replaceChildren();
      const action = (name, fn, disabled = false) => {
        const b = ctl(name, fn);
        b.setAttribute("aria-label", name + " " + titles[id]);
        b.disabled = disabled;
        actions.append(b);
      };
      action("Move earlier", () => move(index, -1), index === 0);
      action("Move later", () => move(index, 1), index === layout.length - 1);
      action(entry.wide ? "Narrow" : "Widen", () => {
        entry.wide = !entry.wide;
        arrange(id);
      });
      action("Remove", () => {
        dispose(id);
        layout.splice(index, 1);
        arrange();
        add.value = id;
        add.focus();
      });
      title.tabIndex = -1;
      if (grid.children[index] !== card) grid.insertBefore(card, grid.children[index] || null);
    }
    if (focus) cards.get(focus)?.title.focus();
    if (!layout.length) hint.textContent = "Add a widget to start this dashboard.";
    if (persist) save();
    refresh();
  }
  function dispose(id) {
    if (id === "workflows") inspection = null;
    if (id === "activity") groupFilter = null;
    const panel = cards.get(id);
    panel?.stop?.();
    panel?.card.remove();
    cards.delete(id);
  }
  function reset() {
    ++epoch;
    for (const id of cards.keys()) dispose(id);
    pending.clear();
    readings.clear();
    catalog.clear();
    manifestAt = 0;
    connecting = false;
    eligible = [];
  }
  function leave() {
    if (!root) return;
    reset();
    clearInterval(timer);
    clearInterval(expiry);
    root.remove();
    root = null;
    editing = false;
  }
  function clear() {
    leave();
    memory.clear();
    scope = "fleet";
    snapshot = null;
    machines = rows = participants = [];
  }
  function show(out, state) {
    snapshot = state;
    const paused = !inventoryReady();
    if (paused !== inventoryPaused) {
      inventoryPaused = paused;
      ++inventoryGeneration;
      manifestAt = 0;
      if (paused) inspection = null;
    }
    if (root) {
      refresh();
      return;
    }
    picker = select("Dashboard scope");
    add = select("Widget type");
    hint = el("small", "");
    hint.setAttribute("role", "status");
    grid = box("widget-grid");
    picker.onchange = () => {
      reset();
      scope = picker.value;
      layout = load();
      arrange(null, false);
      picker.focus();
    };
    edit = ctl("Edit layout", () => {
      editing = !editing;
      edit.textContent = editing ? "Done editing" : "Edit layout";
      edit.setAttribute("aria-pressed", String(editing));
      for (const panel of cards.values()) panel.actions.hidden = !editing;
    });
    const insert = ctl("Add widget", () => {
      if (!add.value) return;
      layout.push({id: add.value, wide: false});
      arrange(add.value);
    });
    root = box("widgets", box("row widget-bar", picker, box("row", add, insert, edit)), hint, grid);
    out.replaceChildren(root);
    layout = load();
    arrange(null, false);
    expiry = setInterval(() => {
      for (const row of root.querySelectorAll("[data-expires]"))
        if (Number(row.dataset.expires) <= Date.now()) row.remove();
    }, 1000);
    timer = setInterval(() => {
      if (!document.hidden && !snapshot.loading.size) refresh();
    }, 15000);
  }
  function inScope(s) {
    return rows.some(({m, r}) => {
      if (m.id !== s.node || r.id !== s.resource) return false;
      if (s.kind === "manager") return r.kind === "manager" && !scope.startsWith("agent:");
      return (s.kind === "report" || s.kind === r.kind) && agentIds(r).includes(s.agent) &&
        (!scope.startsWith("agent:") || scope === "agent:" + s.agent);
    });
  }
  function chooseScope() {
    const fleet = snapshot.fleet;
    const ids = new Set(fleet.flatMap(m => m.resources.flatMap(agentIds)));
    const groups = new Set(fleet.map(m => m.group).filter(Boolean));
    const choices = [["fleet", "All machines"],
      ...[...groups].sort().map(g => ["workspace:" + g, "Workspace · " + g]),
      ...fleet.map(m => ["machine:" + m.id, "Machine · " + m.id]),
      ...[...ids].sort().map(id => ["agent:" + id, "Agent · " + id])];
    if (!choices.some(([key]) => key === scope)) choices.push([scope, scope + " · unavailable"]);
    options(picker, choices);
    picker.value = scope;
    machines = fleet.filter(m => scope === "fleet" || scope === "machine:" + m.id ||
      scope === "workspace:" + m.group || (scope.startsWith("agent:") &&
        (!m.online || m.resources.some(r => agentIds(r).includes(scope.slice(6))))));
    rows = machines.filter(m => m.online).flatMap(m => m.resources.filter(r =>
      !scope.startsWith("agent:") || agentIds(r).includes(scope.slice(6))).map(r => ({m, r})));
    participants = [...new Set(rows.flatMap(({r}) => agentIds(r)))]
      .filter(id => !scope.startsWith("agent:") || scope === "agent:" + id).sort();
    eligible = sourceReady() ? [...catalog.values()].filter(inScope) : [];
    for (const source of readings.keys()) if (!eligible.includes(source) || !wanted(source)) readings.delete(source);
  }
  const wanted = s => s.operations.includes("read") && !privateViews.has(s.view) &&
    (s.view !== "billing" || cards.has("billing")) &&
    (cards.has(s.view) ||
     (cards.has("activity") && ["report","workboard","forge","router"].includes(s.kind)) ||
     (cards.has("reviews") && ["report","harness","forge"].includes(s.kind)) ||
     (cards.has("performance") && ["report","workboard","harness","router"].includes(s.kind)));
  function refresh() {
    chooseScope();
    draw();
    if (!inventoryReady() || snapshot.loading.size || document.hidden) return;
    if (Date.now() - manifestAt > 45000) {
      if (!connecting) void list();
      return;
    }
    for (const source of eligible) {
      if (pending.size >= 6) break;
      if (wanted(source) && !pending.has(source) &&
          Date.now() - (readings.get(source)?.checked || 0) > 10000) void read(source);
    }
  }
  async function list() {
    const generation = epoch, inventory = inventoryGeneration;
    connecting = true;
    let manifest;
    try { manifest = await api("widgets", {op: "manifest"}); } catch {}
    if (generation !== epoch) return;
    connecting = false;
    if (inventory !== inventoryGeneration || !inventoryReady()) {
      refresh();
      return;
    }
    manifestAt = Date.now();
    const before = new Map(catalog);
    catalog.clear();
    if (manifest?.version === 1 && Array.isArray(manifest.sources)) {
      for (const s of manifest.sources) {
        if (!s || !Object.hasOwn(titles, s.view) || !Array.isArray(s.operations) || !s.binding) continue;
        const prior = before.get(s.id);
        catalog.set(s.id, prior?.binding === s.binding ? prior : s);
      }
    }
    refresh();
  }
  async function request(s, op, extra = {}) {
    const inventory = inventoryGeneration;
    const current = () => sourceReady() && inventory === inventoryGeneration && eligible.includes(s);
    let result;
    for (let attempt = 0; attempt < 6; attempt++) {
      if (!current()) throw Error("Source changed");
      try { result = await api("widgets", {op, source: s.id, binding: s.binding, ...extra}); }
      catch (error) {
        if (error.message !== "429") throw error;
        result = {error:"busy"};
      }
      // A previous scope can still be finishing the same read. Never replay a write.
      if (op !== "read" || result.error !== "busy") break;
      await new Promise(resolve => setTimeout(resolve, 100 * 2 ** attempt));
    }
    if (!current() || result.version !== 1 || !result.data)
      throw Error(result.error === "denied" ? "Access denied" : "Unavailable");
    return result;
  }
  async function read(s) {
    const inventory = inventoryGeneration;
    pending.add(s);
    const started = performance.now();
    let result;
    try { result = await request(s, "read"); }
    catch (error) {
      result = {error: error.message === "Access denied" ? error.message : "Unavailable",
        observed: readings.get(s)?.observed};
    }
    pending.delete(s);
    if (inventory !== inventoryGeneration || !eligible.includes(s) || !wanted(s)) return;
    const elapsed = result.data ? Math.round(performance.now() - started) : null;
    readings.set(s, {...result, elapsed, checked: Date.now()});
    if (pending.size < 6 && eligible.some(entry => wanted(entry) && !pending.has(entry) &&
        Date.now() - (readings.get(entry)?.checked || 0) > 10000)) refresh();
    else draw();
  }
  function linkFor(s) {
    return inventoryReady() && eligible.includes(s) && snapshot.apps.find(app => app.node === s.node && app.resource === s.resource);
  }
  function sourceLine(s) {
    const line = box("row widget-source", heading(s.label), el("small", s.node + " / " + s.resource + " · " + (s.agent || "Machine")));
    const app = linkFor(s);
    if (app) line.append(launch(app));
    return line;
  }
  function line(title, detail, state) {
    const row = box("widget-line", box("widget-label", heading(title), el("small", detail)));
    if (state) row.append(badge(state));
    return row;
  }
  function stats(metrics) {
    return box("widget-stats", ...Object.entries(metrics).map(([k,v]) =>
      box("widget-stat", el("strong", v), el("small", k.replaceAll("_", " ")))));
  }
  async function inspect(s, run) {
    if (!sourceReady() || !eligible.includes(s)) return;
    const view = inspection = {s, run, rows: null};
    draw();
    try { view.rows = (await request(s, "inspect", {run})).data.items; }
    catch { view.error = "Inspection unavailable. Check the current run in Forge."; }
    if (view === inspection && eligible.includes(s)) draw();
  }
  function draw() {
    if (!root) return;
    const focus = document.activeElement;
    const active = focus?.closest(".widget");
    const key = focus?.textContent;
    const offline = machines.filter(m => !m.online);
    hint.textContent = (inventoryReady() ? "Inventory · " + stamp(snapshot.readAt) :
      inventoryWaiting() ? "Checking current inventory…" : "Current inventory unavailable") +
      (offline.length ? " · Unknown inventory on " + offline.map(m => m.id).join(", ") : "") +
      (!catalog.size ? " · Inventory only. Connect optional sources with the widget adapter." : "");
    for (const [id, panel] of cards) {
      if (privateViews.has(id)) { panel.update(); continue; }
      const area = panel.body;
      area.replaceChildren();
      if (id === "fleet") {
        area.append(stats({"Agents": participants.length, "Reporting": machines.length - offline.length,
          "Unknown": offline.length, "Resources": rows.length}));
        for (const m of machines) area.append(line(m.id, m.group, m.online ? m.transport.toUpperCase() : "Unknown"));
        if (participants.length) area.append(box("row", ...participants.map(id => ctl(id, () => inspectAgent(id)))));
      } else if (id === "apps") {
        for (const app of inventoryReady() ? snapshot.apps : []) {
          const row = rows.find(({m,r}) => m.id === app.node && r.id === app.resource);
          if (!row) continue;
          const group = box("widget-line", box("widget-label", heading(app.name), el("small", bindingKey(app))));
          const agent = scope.startsWith("agent:") ? scope.slice(6) : null;
          const chat = agent && agentApps(agent, [row]).find(entry => entry.app === app)?.chat;
          group.append(chat ? chatLink(agent, app, false) : launch(app));
          area.append(group);
        }
      } else if (id === "network") {
        const hosts = new Map();
        for (const {m, r} of rows) for (const agent of agentIds(r)) {
          if (!hosts.has(agent)) hosts.set(agent, new Set());
          hosts.get(agent).add(m.id);
        }
        for (const {m, r} of rows) {
          const ids = agentIds(r);
          const targets = [...new Set(ids.flatMap(agent => [...hosts.get(agent)]))].filter(id => id !== m.id);
          const label = ids.length ? ids.join(", ") : "Unassigned";
          const path = line(m.id + " / " + r.id, label + (targets.length ? " ↔ " + targets.join(", ") : ""),
            ids.length > 1 ? "Shared" : names[r.kind]);
          if (ids.length) path.append(ctl("Restart impact", () =>
            window.alert("Configured agents using " + m.id + "/" + r.id + ": " + label +
              (offline.length ? ". Offline machines may have additional dependencies." : ""))));
          area.append(path, box("row", ...observations(r)));
        }
        for (const m of offline) area.append(line(m.id, "Current links unknown", "Offline"));
        area.append(el("small", "Links are configured by agent ID. They do not measure traffic."));
        for (const [s, result] of readings) {
          if (Number.isFinite(result.elapsed)) area.append(line(s.label, s.node + " / " + s.resource +
            " · Manager read at " + stamp(result.observed), result.elapsed + " ms"));
        }
      } else if (id === "catalog") {
        area.append(el("small", "Catalog tags are release references. Installed versions and compatibility require an inventory report."));
        for (const {m,r} of rows) {
          const product = softwareCatalog.find(entry => entry.kind === r.kind);
          const entry = line(r.id, m.id + " · " + names[r.kind],
            r.mcp_transport || r.actions.join(" / ") || "Observe");
          if (product) {
            const repo = product.upstream ? product.repo : "soulsteads/" + product.repo;
            entry.append(open(new URL("https://github.com/" + repo + "/releases/tag/" + product.tag),
              "Catalog " + product.tag));
          }
          area.append(entry, box("row", ...observations(r)));
        }
        area.append(ctl("Inspect software", () => navigate("Software")));
      } else if (id === "activity") {
        feed(area);
      }
      for (const s of eligible.filter(wanted)) {
        const result = readings.get(s);
        const data = result?.data;
        const direct = s.view === id;
        if (!direct && s.view === "billing") continue;
        const review = id === "reviews" && (data?.reviews?.length || data?.reviews_unavailable);
        const metric = id === "performance" && Object.keys(data?.metrics || {}).length;
        if (!direct && !review && !metric) continue;
        area.append(sourceLine(s));
        if (!data) {
          area.append(el("small", result ? result.error + (result.observed ? " · Last success " + stamp(result.observed) : "") : "Loading…"));
          continue;
        }
        area.append(el("small", "Updated " + stamp(data.published || result.observed)));
        if ((direct || metric) && data.metrics) area.append(stats(data.metrics));
        if (data.period && (direct || metric)) area.append(el("small", "Period · " + data.period));
        if (direct && id === "billing")
          area.append(el("small", "Amounts cover matched receipts for this source and period. Check coverage before comparing with an invoice."));
        if (direct && s.kind === "messaging" && id === "delivery")
          area.append(el("small", "Workspace covers up to 24 recent turns. Accepted counts completed text replies the connector handled successfully. Recipient delivery is unknown."));
        if (s.view === "sessions" && direct) area.append(el("small", "Only reported activity is shown. Missing tool, context and subagent data is unknown."));
        if (s.kind === "router" && direct) area.append(el("small", "Router-wide totals since startup. Route attempts cover five minutes. Probes and queue are latest samples."));
        if (s.kind === "harness" && (metric || direct)) area.append(el("small", "Seven-day usage and tool counts. Context estimates use a one-byte test input for the first listed session."));
        const columns = new Map();
        if (direct && s.kind === "gateway")
          area.append(el("small", "Gateway limits approval and authorization details to operators."));
        if (direct && !(data.items?.length || data.reviews?.length || data.events?.length) && !Object.keys(data.metrics || {}).length)
          area.append(el("small", "No matching records."));
        if (direct) for (const row of data.items || []) {
          if (row.expires && row.expires <= Date.now()) continue;
          const label = line(row.title, row.detail + (row.expires ? " · Expires " + stamp(row.expires) : ""), row.state);
          if (row.expires) label.dataset.expires = String(row.expires);
          const app = linkFor(s);
          if (s.kind === "workboard" && app && row.key) {
            const url = new URL(app.url);
            url.searchParams.set("project", row.project);
            url.searchParams.set("issue", row.key);
            label.append(open(url, "Open " + row.key));
          }
          if (s.operations.includes("inspect") && row.run) {
            if (app && s.kind === "forge") {
              const url = new URL(app.url);
              url.hash = "/runs/" + encodeURIComponent(row.run);
              label.append(open(url, "Open run in Forge"));
            }
            const expanded = inspection?.s === s && inspection.run === row.run;
            label.append(ctl(expanded ? "Hide steps" : "Inspect run", () => {
              if (expanded) { inspection = null; draw(); }
              else void inspect(s, row.run);
            }));
            if (expanded) {
              const details = box("widget-steps");
              if (!inspection.rows?.length) details.append(el("small", inspection.error ||
                (inspection.rows ? "No recorded steps" : "Loading steps…")));
              for (const step of inspection.rows || []) details.append(line(step.title, step.detail, step.state));
              label.append(details);
            }
          }
          if (id === "tasks") {
            const state = row.state || "Unknown";
            if (!columns.has(state)) columns.set(state, box("widget-column", heading(state)));
            columns.get(state).append(label);
          } else area.append(label);
        }
        if (columns.size) area.append(box("widget-columns", ...columns.values()));
        if (id === "reviews" && data.reviews_unavailable)
          area.append(el("small", "Forge approvals unavailable. Check the workflow in Forge."));
        if (id === "reviews") for (const row of data.reviews || []) {
          if (row.expires && row.expires <= Date.now()) continue;
          const reviewLine = line(row.title, row.detail + (row.expires ? " · Expires " + stamp(row.expires) : ""), row.state);
          if (row.expires) reviewLine.dataset.expires = String(row.expires);
          area.append(reviewLine);
        }
      }
      if (id === "reviews" && cards.get("chat")?.review) {
        const {source, count} = cards.get("chat").review;
        if (eligible.includes(source)) area.append(sourceLine(source), line(source.target, "Pending chat reviews", String(count)));
      }
      if (id === "reviews") area.append(el("small", "Review requests and verify current permissions in the issuing application."));
      if (!area.childElementCount) area.append(text("No matching source in this scope."));
      if (active === panel.card && !focus.isConnected) {
        const replacement = [...area.querySelectorAll("a,button")].find(n => n.textContent === key && n.href === focus.href);
        (replacement || panel.title).focus({preventScroll:true});
      }
    }
  }
  function open(url, name) {
    const a = el("a", name + " ↗");
    a.href = url.href;
    a.target = "_blank";
    a.rel = "noopener noreferrer";
    return a;
  }
  function feed(area) {
    const entries = [], seen = new Set();
    for (const receipt of snapshot.receipts) {
      if (rows.some(({m,r}) => m.id === receipt.node && r.id === receipt.id))
        entries.push({at:receipt.time * 1000, title:receipt.action, state:receipt.outcome, detail:receipt.node + " / " + receipt.id});
    }
    for (const [source, reading] of readings) {
      for (const event of reading.data?.events || []) {
        const key = JSON.stringify([source.id, event.id]);
        if (seen.has(key) || !event.id || !Number.isFinite(event.at)) continue;
        seen.add(key);
        entries.push({...event, source});
      }
    }
    if (groupFilter) area.append(ctl("Show all events", () => { groupFilter = null; draw(); }));
    const filtered = groupFilter ? entries.filter(e => e[groupFilter[0]] === groupFilter[1]) : entries;
    for (const e of filtered.sort((a,b) => b.at - a.at).slice(0,50)) {
      const row = line(e.title, [stamp(e.at), e.source?.label, e.detail, e.task, e.session].filter(Boolean).join(" · "), e.state);
      for (const field of ["task","session"]) {
        if (!groupFilter && e[field] && entries.some(other => other !== e && other[field] === e[field]))
          row.append(ctl("Related " + field, () => { groupFilter = [field, e[field]]; draw(); }));
      }
      const app = e.source && linkFor(e.source);
      if (app) row.append(launch(app));
      else if (!e.source) row.append(ctl("Receipt", () => navigate("Activity")));
      area.append(row);
    }
  }
  function setupPrivate(id) {
    const panel = cards.get(id);
    const choose = select(titles[id] + " source");
    const start = ctl(id === "preview" ? "Start preview" : id === "chat" ? "Open conversation" : "Search", begin);
    const stop = ctl(id === "preview" ? "Stop preview" : "Close", () => { close(); draw(); });
    const status = el("small");
    status.setAttribute("role", "status");
    const results = box("widget-results");
    const prompt = el(id === "chat" ? "textarea" : "input");
    prompt.setAttribute("aria-label", id === "chat" ? "Message" : "Memory query");
    prompt.maxLength = id === "chat" ? 4000 : 500;
    const send = ctl("Send", submit);
    send.className = "primary";
    const retry = ctl("Check conversation", () => poll(active));
    const composer = box("widget-compose", prompt, send);
    const controls = box("row", choose);
    const recent = ctl("Recent memories", () => begin(true));
    function allowBrowse() {
      recent.hidden = !!active || !eligible.find(s => s.id === choose.value)?.operations.includes("recent");
    }
    if (id === "knowledge") {
      controls.append(prompt, recent);
      choose.onchange = allowBrowse;
    }
    controls.append(start, stop);
    panel.body.append(controls, status, results);
    if (id === "chat") panel.body.append(composer, retry);
    let active, tick, changed = 0, busy = false, revision, conversation, unconfirmed = false;
    let paused = false, sending = false;
    function close() {
      ++changed;
      clearTimeout(tick);
      active = null;
      panel.review = null;
      revision = conversation = undefined;
      busy = unconfirmed = sending = false;
      choose.disabled = false;
      start.hidden = false;
      stop.hidden = retry.hidden = composer.hidden = true;
      status.textContent = prompt.value = "";
      prompt.disabled = false;
      results.replaceChildren();
    }
    function begin(browse = false) {
      if (!sourceReady()) return;
      const s = eligible.find(entry => entry.id === choose.value && entry.view === id);
      const listing = browse === true && id === "knowledge";
      if (!s || (listing && !s.operations.includes("recent")) ||
          (!listing && id === "knowledge" && !prompt.value.trim())) return;
      active = s;
      choose.disabled = true;
      if (id === "knowledge") {
        recent.hidden = true;
        prompt.disabled = true;
      }
      start.hidden = true;
      stop.hidden = false;
      results.replaceChildren();
      void poll(s, listing);
    }
    async function poll(s, listing = false) {
      if (!sourceReady() || !eligible.includes(s) || !s || busy || s !== active) return;
      clearTimeout(tick);
      const token = ++changed;
      busy = true;
      const op = listing ? "recent" : id === "preview" ? "frame" : id === "knowledge" ? "search" : "read";
      if (!results.childElementCount) status.textContent = "Connecting…";
      try {
        const {data, observed} = await request(s, op, op === "search" ? {text:prompt.value} : {});
        if (token !== changed) return;
        if (id === "chat") {
          const transcript = data.turns.map(t => box("widget-turn", heading("You"), text(t.text),
            heading(s.target), text(t.reply || t.state)));
          const wasEnd = results.scrollHeight - results.scrollTop - results.clientHeight < 36;
          const offset = results.scrollTop;
          results.replaceChildren(...transcript);
          results.scrollTop = wasEnd ? results.scrollHeight : offset;
          revision = data.revision;
          conversation = data.conversation;
          panel.review = data.pending ? {source:s, count:data.pending} : null;
          composer.hidden = !s.operations.includes("send");
          send.disabled = data.turns.some(t => t.state === "running");
          status.textContent = (unconfirmed ? "Check the transcript before sending again. " : "") +
            (data.pending ? data.pending + " pending reviews. " : "") + "Updated " + stamp(observed);
          retry.hidden = true;
          draw();
        } else if (id === "preview") {
          if (data.idle) {
            close();
            status.textContent = "No active browser session. Start a browser in Agent Computer, then reconnect.";
            const app = linkFor(s);
            if (app) results.append(launch(app));
            return;
          }
          if (!/^iVBORw0KGgo[A-Za-z0-9+/=]+$/.test(data.png)) throw Error("Unavailable");
          const image = el("img");
          image.alt = "Read-only preview from " + s.label;
          image.src = "data:image/png;base64," + data.png;
          results.replaceChildren(image);
          status.textContent = "View only · " + stamp(observed) + (data.tab ? " · Tab " + data.tab : "") +
            (data.manual ? " · Manual session" : "");
        } else {
          results.replaceChildren(...data.items.map(r => line(r.title, r.detail, r.state)));
          if (data.metrics) results.prepend(stats(data.metrics));
          const label = listing ? " recent memories" : " matching memories";
          status.textContent = [data.items.length + label, data.index, stamp(observed)].filter(Boolean).join(" · ");
        }
        const app = linkFor(s);
        if (app && id === "preview") {
          const handoff = open(new URL(app.url), "Open Computer for control");
          handoff.onclick = event => {
            if (!sourceReady() || active !== s || linkFor(s)?.url !== app.url) {
              event.preventDefault();
              return;
            }
            close();
            status.textContent = "Preview stopped. Sign in to Computer and choose Take control. Return control there when finished.";
          };
          results.append(handoff);
        } else if (app) results.append(id === "chat" && app.chat_agents?.[s.agent] === s.target
          ? chatLink(s.agent, app, false) : launch(app));
        busy = false;
        if (id !== "knowledge") tick = setTimeout(() => {
          if (!document.hidden) void poll(s);
          else if (id === "preview") close();
          else {
            send.disabled = true;
            retry.hidden = false;
            status.textContent = "Updates paused. Check the conversation to resume.";
          }
        }, id === "chat" ? 3000 : 1500);
      } catch (error) {
        if (token !== changed) return;
        busy = false;
        if (id === "chat" && error.message !== "Access denied") {
          panel.review = null;
          send.disabled = true;
          revision = undefined;
          retry.hidden = false;
          status.textContent = "Disconnected. Draft retained. Check the conversation before sending.";
        } else {
          close();
          status.textContent = "Access denied or source unavailable. Reconnect in the original application.";
        }
      }
    }
    async function submit() {
      if (!sourceReady() || !eligible.includes(active) || !active || revision === undefined || !prompt.value.trim() || send.disabled) return;
      if (unconfirmed && !window.confirm("The last send was not confirmed. Send this draft now?")) return;
      const token = ++changed;
      clearTimeout(tick);
      sending = busy = send.disabled = prompt.disabled = true;
      status.textContent = "Sending…";
      try {
        const {data} = await request(active, "send", {revision, conversation, text: prompt.value});
        if (token !== changed) return;
        if (data.accepted !== true) throw Error("Unknown");
        prompt.value = "";
        unconfirmed = false;
        prompt.disabled = busy = sending = false;
        status.textContent = "Accepted. Checking for a reply…";
        await poll(active);
      } catch {
        if (token !== changed) return;
        prompt.disabled = busy = sending = false;
        unconfirmed = true;
        revision = undefined;
        retry.hidden = false;
        status.textContent = "Send unconfirmed. Draft retained. Check the conversation before retrying.";
      }
    }
    close();
    panel.stop = close;
    panel.update = () => {
      const sources = eligible.filter(s => s.view === id);
      if (!sourceReady()) {
        if (!paused) {
          paused = true;
          ++changed;
          clearTimeout(tick);
          if (sending) unconfirmed = true;
          sending = busy = false;
          panel.review = null;
          revision = undefined;
          results.replaceChildren();
        }
        choose.disabled = start.disabled = send.disabled = retry.disabled = recent.disabled = true;
        prompt.disabled = id === "knowledge";
        status.textContent = inventoryWaiting() || inventoryReady()
          ? "Checking current inventory and source. Actions paused."
          : "Current inventory unavailable. Actions paused.";
        return;
      }
      const rechecked = paused;
      paused = false;
      recent.disabled = retry.disabled = false;
      if (active && !sources.includes(active)) {
        if (id === "chat" && prompt.value) {
          ++changed;
          clearTimeout(tick);
          panel.review = null;
          results.replaceChildren();
          send.disabled = true;
          prompt.disabled = false;
          revision = undefined;
          if (sending) unconfirmed = true;
          sending = busy = false;
          retry.hidden = true;
          status.textContent = unconfirmed
            ? "Source disconnected. Send status unknown. Copy your draft before closing and verify in Messaging."
            : "Source disconnected. Unsent draft retained. Copy your draft before closing.";
          return;
        }
        close();
        status.textContent = "Source changed or disconnected.";
      }
      if (rechecked && active) {
        if (id === "chat") {
          send.disabled = true;
          retry.hidden = false;
          status.textContent = unconfirmed ? "Send unconfirmed. Draft retained. Check the conversation before retrying."
            : "Inventory checked. Check the conversation before sending.";
          if (!busy && !unconfirmed && !prompt.value.trim()) void poll(active);
        } else if (id === "preview") {
          if (!busy) void poll(active);
        } else {
          const query = prompt.value;
          close();
          prompt.value = query;
          status.textContent = "Inventory checked. Submit the search again or choose Recent memories.";
        }
      }
      if (!active) {
        prompt.disabled = false;
        options(choose, sources.map(s => [s.id, [s.label, s.node + "/" + s.resource, s.agent, s.target, s.scope].filter(Boolean).join(" · ")]));
        choose.disabled = start.disabled = !sources.length;
        if (id === "knowledge") allowBrowse();
        if (!sources.length) status.textContent = "No matching source in this scope.";
        else if (status.textContent === "No matching source in this scope." || (rechecked && status.textContent.endsWith("Actions paused."))) status.textContent = "";
      }
    };
  }
  return {show, leave, clear};
};
