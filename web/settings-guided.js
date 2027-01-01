"use strict";
// Keep component registration separate from explicit Docker lifecycle grants.
window.ManagerSettingsGuided = (() => {
  function dockerSettings(out, { api, el, text, box, btn, dirty, refresh }, names) {
    const machine = el("select");
    for (const name of names) if (name.startsWith("node:")) machine.add(new Option(name.slice(5), name));
    if (!machine.options.length) return;
    const field = (caption, control) => {
      const label = el("label", caption);
      control.setAttribute("aria-label", caption);
      label.append(control);
      return label;
    };
    const status = el("p");
    status.setAttribute("role", "status");
    const controls = box("docker-controls");
    const load = btn("Load Docker settings", () => request());
    const card = box("card settings-guided", el("h2", "Local Docker access"),
      text("Choose a trusted engine. Access to a rootful Docker socket is privileged. SSH policies stay on their owning hosts."),
      field("Docker machine", machine), load, status, controls);
    out.append(card);
    machine.onchange = () => { controls.replaceChildren(); status.textContent = ""; };

    async function request(edit, summary) {
      if (dirty()) { status.textContent = "Save or discard the advanced editor changes first."; return; }
      const name = machine.value;
      const node = name.slice(5);
      if (edit && !window.confirm(`Change Docker access on ${node}?\n${summary}`)) return;
      const route = "settings/docker/" + encodeURIComponent(node);
      load.disabled = machine.disabled = true;
      controls.replaceChildren();
      status.textContent = edit ? "Saving Docker access…" : "Reading Docker access…";
      let saved = false;
      try {
        if (edit) {
          await api(route, { edit });
          saved = true;
          if (!dirty()) await refresh(name);
        }
        const data = await api(route, {});
        if (!card.isConnected) return;
        status.textContent = (saved ? "Docker access saved. " : "") +
          (data.docker?.observe ? `Engine status: ${data.report.status}. Refresh Containers to see current access.` : "Docker observation is off.");
        renderPolicy(data);
      } catch (error) {
        status.textContent = (saved ? "Saved. Reload Docker settings to verify. " : "") + error.message;
      } finally { load.disabled = machine.disabled = false; }
    }

    function renderPolicy({ revision, docker, report, sockets }) {
      const save = (change, summary) => request({ revision, change }, summary);
      if (!docker?.observe) {
        const socket = el("select");
        for (const path of sockets) socket.add(new Option(path, path));
        controls.append(field("Docker socket", socket),
          btn("Enable observation", () => save({ kind: "observe", socket: socket.value },
            "Enable read-only inventory through " + socket.value)));
        return;
      }
      const grants = new Map(docker.control.map(g => [g.id, g.actions]));
      const rows = new Map(report.containers.map(c => [c.id, c]));
      controls.append(text("Socket: " + docker.socket));
      if (!grants.size) controls.append(btn("Disable observation", () => save({ kind: "disable" }, "Stop Docker observation.")));
      else controls.append(text("Revoke all grants before disabling observation."));
      if (report.truncated || report.partial) controls.append(text("The engine returned an incomplete inventory."));
      if (!rows.size && !grants.size) return;
      const target = el("select");
      for (const id of new Set([...rows.keys(), ...grants.keys()])) {
        const label = rows.has(id) ? rows.get(id).name || "Unnamed" : "Missing";
        target.add(new Option(`${label} · ${id.slice(0, 12)}${grants.has(id) ? " · granted" : ""}`, id));
      }
      const actions = box("docker-actions");
      function select() {
        const id = target.value;
        const granted = grants.get(id) || [];
        const choices = new Map();
        actions.replaceChildren(text("Full container ID"), el("code", id),
          text("Current grant: " + (granted.join(", ") || "none")));
        if (rows.has(id)) {
          for (const action of new Set(["start", "restart", "stop", ...granted])) {
            const input = el("input");
            input.type = "checkbox";
            input.checked = granted.includes(action);
            choices.set(action, input);
            actions.append(field("Allow " + action, input));
          }
          const apply = btn("Save container access", () => {
            const allowed = [...choices.keys()].filter(action => choices.get(action).checked);
            if (!allowed.length) { status.textContent = "Choose an action or revoke the current grant."; return; }
            save({ kind: "control", id, actions: allowed }, `${docker.socket}\n${id}\nAllow only ${allowed.join(", ")}.`);
          });
          actions.append(apply);
        }
        if (granted.length) actions.append(btn("Revoke container access", () =>
          save({ kind: "control", id, actions: [] }, `${docker.socket}\nRevoke all actions for ${id}.`)));
      }
      target.onchange = select;
      controls.append(field("Docker container", target), actions);
      select();
    }
  }

  function render(out, { api, el, text, box, btn, dirty, refresh }) {
    const componentCard = box("card settings-guided");
    const applicationCard = box("card settings-guided");
    const componentStatus = el("p");
    const applicationStatus = el("p");
    componentStatus.setAttribute("role", "status");
    applicationStatus.setAttribute("role", "status");
    const applicationHeading = el("h2", "Connect an application");
    applicationHeading.tabIndex = -1;
    const continueButton = btn("Continue to application", () => applicationHeading.focus());
    continueButton.hidden = true;
    const field = (caption, type = "text") => {
      const label = el("label", caption);
      const input = el("input");
      input.type = type;
      label.append(input);
      return [label, input];
    };
    const nodeLabel = el("label", "Local machine");
    const node = el("select");
    node.setAttribute("aria-label", "Local machine");
    nodeLabel.append(node);
    const [resourceLabel, resource] = field("Resource ID");
    const kindLabel = el("label", "Component type");
    const kind = el("select");
    kind.setAttribute("aria-label", "Component type");
    for (const [value, label] of [["hermes", "Hermes profile"], ["home", "Agent Home"], ["messaging", "Messaging"], ["workboard", "Workboard"], ["router", "Model Router"], ["openclaw", "OpenClaw"], ["harness", "Agent Harness"], ["runtime", "Other agent runtime"], ["acp", "ACP"], ["computer", "Agent Computer"], ["chat-connector", "Chat Connector"], ["gateway", "Gateway"], ["forge", "Forge"], ["skillstore", "Skillstore"], ["hindsight", "Hindsight"]]) kind.add(new Option(label, value));
    kind.value = "messaging";
    kindLabel.append(kind);
    const [pathLabel, path] = field("Existing absolute path (optional)");
    const [portLabel, port] = field("Local TCP port (optional)", "number");
    port.min = "1"; port.max = "65535";
    const [agentLabel, agent] = field("Logical agent ID (optional)");
    const idValid = value => /^[A-Za-z0-9][A-Za-z0-9_.-]{0,63}$/.test(value);
    async function append(route, input, name, success, status) {
      if (dirty()) { status.textContent = "Save or discard the advanced editor changes first."; return false; }
      status.textContent = "Validating and saving…";
      try {
        await api("settings/" + route, input);
        await refresh(name);
        status.textContent = success;
        return true;
      } catch (error) { status.textContent = error.message || "Could not save. Check the fields and try again."; return false; }
    }
    const addResource = btn("Add local component", async () => {
      if (!node.value || !idValid(resource.value) || (agent.value && !idValid(agent.value)) ||
          (!path.value && !port.value) || (path.value && !path.value.startsWith("/")) ||
          (port.value && (!port.checkValidity() || !Number.isInteger(Number(port.value))))) {
        componentStatus.textContent = "Choose a local machine, a valid resource ID, and an absolute path or port. IDs use letters, numbers, dots, underscores and hyphens.";
        return;
      }
      addResource.disabled = true;
      try {
        if (await append("component", { node: node.value.slice(5), id: resource.value, kind: kind.value, path: path.value || null, port: port.value ? Number(port.value) : null, agent: agent.value || null }, node.value, "Component saved. Refresh inventory to see it. This registration only observes the selected path or port.", componentStatus)) {
          continueButton.hidden = false;
          machine.value = node.value.slice(5);
          binding.value = resource.value;
          display.value = "tab";
          frameHint.hidden = true;
          chat.open = false;
          logical.value = "";
          workspace.value = "";
          if (kind.value === "messaging") {
            logical.value = agent.value;
            if (!name.value) name.value = "Workspace";
            if (port.value && !url.value) url.value = `http://127.0.0.1:${port.value}/`;
          }
        }
      }
      finally { addResource.disabled = false; }
    }, "primary");
    const [machineLabel, machine] = field("Application machine ID");
    const [bindingLabel, binding] = field("Application resource ID");
    const [nameLabel, name] = field("Application name");
    const [urlLabel, url] = field("Application URL", "url");
    const displayLabel = el("label", "Open application in");
    const display = el("select");
    display.setAttribute("aria-label", "Open application in");
    display.add(new Option("New tab", "tab"));
    display.add(new Option("Manager frame and new tab", "frame"));
    displayLabel.append(display);
    const frameHint = text("Only frame a trusted, separate origin that permits embedding. Soulsteads dashboards and Workspace require a new tab. Browser privacy settings can prevent sign-in inside a frame.");
    frameHint.hidden = true;
    display.onchange = () => { frameHint.hidden = display.value !== "frame"; };
    const chat = el("details");
    const [logicalLabel, logical] = field("Manager agent ID");
    const [workspaceLabel, workspace] = field("Workspace agent ID");
    chat.append(el("summary", "Add a Messaging chat shortcut (optional)"),
      text("Match a logical ID on this resource to a Workspace agent. Use the Workspace root URL. Leave the Workspace ID blank to choose the chat after opening Messaging."),
      logicalLabel, workspaceLabel);
    const addApp = btn("Add application", async () => {
      let target;
      try { target = new URL(url.value); } catch { /* validation below */ }
      if (!idValid(machine.value) || !idValid(binding.value) || !name.value.trim() || name.value.length > 64 ||
          !target || !["http:", "https:"].includes(target.protocol) || target.username || target.password || target.search || target.hash) {
        applicationStatus.textContent = "Enter valid machine and resource IDs, a name, and an HTTP or HTTPS application URL without credentials, query or fragment.";
        return;
      }
      if (display.value === "frame" && workspace.value) {
        applicationStatus.textContent = "Choose New tab for a Messaging chat shortcut.";
        display.focus();
        return;
      }
      if (workspace.value && (!idValid(logical.value) || target.pathname !== "/" ||
          !/^[a-z0-9][a-z0-9-]{0,63}$/.test(workspace.value))) {
        applicationStatus.textContent = "Check both agent IDs and the Workspace root URL.";
        chat.open = true;
        return;
      }
      const shortcut = workspace.value ? { chat_agent: logical.value, workspace_agent: workspace.value } : {};
      addApp.disabled = true;
      try { await append("application", { node: machine.value, resource: binding.value, name: name.value, url: url.value, embed: display.value === "frame", ...shortcut }, "fleet", "Application saved. Restart Manager after pending actions finish to load the binding.", applicationStatus); }
      finally { addApp.disabled = false; }
    }, "primary");
    const messagingGuide = el("a", "Set up Messaging Workspace");
    messagingGuide.href = "https://github.com/soulsteads/soulsteads-agent-messaging#readme";
    messagingGuide.target = "_blank";
    messagingGuide.rel = "noopener noreferrer";
    componentCard.append(el("h2", "Add a local component"), text("Register an existing component for observation. This does not install, start, or grant control over it."), messagingGuide, nodeLabel, resourceLabel, kindLabel, pathLabel, portLabel, agentLabel, box("row", addResource, continueButton), componentStatus);
    applicationCard.append(applicationHeading, text("Bind an existing application's URL to its registered resource. Use an address reachable from your browser, especially when connecting remotely. The application keeps its own sign-in and settings."), machineLabel, bindingLabel, nameLabel, urlLabel, displayLabel, frameHint, chat, addApp, applicationStatus);
    out.append(componentCard, applicationCard);
    api("settings").then(names => {
      dockerSettings(out, { api, el, text, box, btn, dirty, refresh }, names);
      for (const item of names.filter(name => name.startsWith("node:"))) node.add(new Option(item.slice(5), item));
      if (node.options.length === 1) machine.value = node.value.slice(5);
      if (!node.options.length) { addResource.disabled = true; componentStatus.textContent = "No local machine policy is available for guided registration."; }
    }).catch(() => { addResource.disabled = true; componentStatus.textContent = "Could not list local machines. Sign in again or use the host CLI."; });
  }
  return { render };
})();
