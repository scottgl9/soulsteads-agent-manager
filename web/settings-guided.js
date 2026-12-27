"use strict";
// Append observation-only registrations to the latest validated document.
window.ManagerSettingsGuided = (() => {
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
    for (const [value, label] of [["hermes", "Hermes profile"], ["home", "Agent Home"], ["messaging", "Messaging"], ["workboard", "Workboard"], ["router", "Model Router"], ["openclaw", "OpenClaw"], ["harness", "Agent Harness"], ["gateway", "Gateway"], ["forge", "Forge"], ["skillstore", "Skillstore"], ["hindsight", "Hindsight"]]) kind.add(new Option(label, value));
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
          if (kind.value === "messaging") {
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
    const addApp = btn("Add application", async () => {
      let target;
      try { target = new URL(url.value); } catch { /* validation below */ }
      if (!idValid(machine.value) || !idValid(binding.value) || !name.value.trim() || name.value.length > 64 ||
          !target || !["http:", "https:"].includes(target.protocol) || target.username || target.password || target.search || target.hash) {
        applicationStatus.textContent = "Enter valid machine and resource IDs, a name, and an HTTP or HTTPS application URL without credentials, query or fragment.";
        return;
      }
      addApp.disabled = true;
      try { await append("application", { node: machine.value, resource: binding.value, name: name.value, url: url.value }, "fleet", "Application saved. Restart Manager after pending actions finish to load the binding.", applicationStatus); }
      finally { addApp.disabled = false; }
    }, "primary");
    const messagingGuide = el("a", "Set up Messaging Workspace");
    messagingGuide.href = "https://github.com/soulsteads/soulsteads-agent-messaging#readme";
    messagingGuide.target = "_blank";
    messagingGuide.rel = "noopener noreferrer";
    componentCard.append(el("h2", "Add a local component"), text("Register an existing component for observation. This does not install, start, or grant control over it."), messagingGuide, nodeLabel, resourceLabel, kindLabel, pathLabel, portLabel, agentLabel, box("row", addResource, continueButton), componentStatus);
    applicationCard.append(applicationHeading, text("Bind an existing application's URL to its registered resource. Use an address reachable from your browser, especially when connecting remotely. The application keeps its own sign-in and settings."), machineLabel, bindingLabel, nameLabel, urlLabel, addApp, applicationStatus);
    out.append(componentCard, applicationCard);
    api("settings").then(names => {
      for (const item of names.filter(name => name.startsWith("node:"))) node.add(new Option(item.slice(5), item));
      if (node.options.length === 1) machine.value = node.value.slice(5);
      if (!node.options.length) { addResource.disabled = true; componentStatus.textContent = "No local machine policy is available for guided registration."; }
    }).catch(() => { addResource.disabled = true; componentStatus.textContent = "Could not list local machines. Sign in again or use the host CLI."; });
  }
  return { render };
})();
