// Use text nodes for all peer and control-plane data.
window.ManagerTailnet = (() => {
  const element = (tag, value, className) => {
    const node = document.createElement(tag);
    if (value) node.textContent = value;
    if (className) node.className = className;
    return node;
  };
  const button = (caption, action) => {
    const node = element("button", caption);
    node.type = "button";
    node.onclick = action;
    return node;
  };
  const field = (caption, input) => {
    const label = element("label", caption);
    label.append(input);
    return label;
  };
  const link = (caption, href) => {
    const a = element("a", caption);
    a.href = href;
    a.target = "_blank";
    a.rel = "noopener noreferrer";
    return a;
  };
  function open(api, enroll, getSession) {
    if (document.getElementById("tailnet")) return;
    const session = getSession();
    const modal = element("dialog", "", "card");
    modal.id = "tailnet";
    modal.setAttribute("aria-label", "Tailnet");
    const notice = element("p");
    notice.setAttribute("role", "status");
    const panel = element("div");
    const refresh = button("Refresh", () => request());
    const close = () => modal.close();
    const controls = element("div", "", "row");
    controls.append(refresh, button("Close", close));
    modal.append(element("h2", "Tailnet"), controls, notice, panel);
    document.body.append(modal);
    let timer, busy = false, attempts = 0, refreshingName = false;
    modal.onclose = () => {
      clearTimeout(timer);
      window.removeEventListener("pagehide", close);
      modal.remove();
    };
    window.addEventListener("pagehide", close);
    modal.showModal();
    async function request(action, automatic = false) {
      if (busy || !modal.open || session !== getSession()) return;
      clearTimeout(timer);
      if (!automatic) {
        attempts = 0;
        refreshingName = action?.op === "rename";
      }
      busy = true;
      refresh.disabled = true;
      try {
        if (action) {
          notice.textContent = "Updating local client…";
          const result = await api("tailnet", action);
          if (result.error) {
            notice.textContent = result.error;
            return;
          }
          if (!modal.open || session !== getSession()) return;
        }
        const data = await api("tailnet", {op: "status"});
        if (!modal.open || session !== getSession()) return;
        if (data.error) {
          panel.replaceChildren();
          notice.textContent = data.error;
          return;
        }
        notice.textContent = [data.provider, data.state, data.network].filter(Boolean).join(" · ");
        // A poll for authorization or a listener must not discard an edited name.
        if (!automatic || !panel.querySelector("details[open] :focus")) render(data);
        const waiting = ["NeedsMachineAuth", "Starting"].includes(data.state) ||
          (data.state === "NeedsLogin" && (action?.op === "join" || automatic || data.authorization)) ||
          (data.state === "Running" && (refreshingName ||
            (["pending", "configured"].includes(data.binding) && !data.listeners.length)));
        if (waiting && ++attempts <= (data.state === "Running" ? 3 : 60)) {
          timer = setTimeout(() => request(null, true), 2500);
        }
      } catch (error) {
        panel.replaceChildren();
        notice.textContent = ["401", "403", "409"].includes(error.message)
          ? "Sign in again as the local owner to manage this client." : "Could not contact Manager. Try Refresh.";
      } finally {
        busy = false;
        refresh.disabled = false;
      }
    }
    function render(data) {
      const device = data.device;
      panel.replaceChildren(element("p", data.control));
      if (device?.name) panel.append(element("p", "Device hostname · " + device.name));
      if (device?.dns) {
        panel.append(element("strong", device.dns));
        if (data.state === "Running" && device.name && device.dns.split(".")[0] !== device.name.toLowerCase()) {
          panel.append(element("p", data.provider + " assigned a different DNS name. Use the address above. " +
            "Refresh after a rename. If it stays different, ask your network administrator to check the node name."));
        }
      }
      if (device?.addresses.length) panel.append(element("p", device.addresses.join(" · ")));
      const row = element("div", "", "row");
      const connected = data.state === "Running";
      const joining = ["NeedsLogin", "NoState"].includes(data.state);
      const change = (action, message) => {
        if (window.confirm(message)) request(action);
      };
      if (!data.can_manage) {
        panel.append(element("p", "Open Manager on the host to change the local client."));
      } else {
        if (data.authorization) {
          panel.append(link("Approve this device ↗", data.authorization),
            element("p", "Finish registration with the network administrator, then refresh."));
        } else if (data.state === "NeedsMachineAuth") {
          panel.append(element("p", "Waiting for device approval by the network administrator."));
        }
        if (joining || connected) {
          const name = element("input");
          name.name = "hostname";
          name.maxLength = 63;
          name.value = (connected ? device?.name : "") || data.hostname || "auto";
          const edit = element("details");
          edit.open = joining && !data.authorization;
          edit.append(element("summary", joining ? "Join a network" : "Change hostname"),
            field("Device hostname", name),
            element("p", "Use auto for a stable generated name. This changes the Tailscale name for the whole host."));
          if (joining) {
            const provider = element("select");
            provider.append(new Option("Tailscale"), new Option("Headscale"));
            provider.value = data.provider;
            const server = element("input");
            server.type = "url";
            server.placeholder = "https://headscale.example.org";
            if (data.provider === "Headscale") server.value = data.control;
            const label = field("Headscale HTTPS origin", server);
            provider.onchange = () => { label.hidden = provider.value !== "Headscale"; };
            provider.onchange();
            edit.append(field("Provider", provider), label, button("Join network", () => {
              const target = provider.value === "Headscale" ? server.value.trim() : null;
              change({op: "join", login_server: target, hostname: name.value.trim()},
                "Register this host with " + (target ?? "Tailscale") + " using the selected hostname?");
            }));
          } else {
            edit.append(button("Rename device", () => change({op: "rename", hostname: name.value.trim()},
              "Change this host’s network name? This can change its DNS address for other applications.")));
          }
          panel.append(edit);
        }
        if (connected) row.append(button("Disconnect", () => change({op: "disconnect"}, "Disconnect the whole host from the network?")));
        if (data.state === "Stopped") row.append(button("Reconnect", () => request({op: "connect"})));
        if (!joining) row.append(button("Sign out device", () => change({op: "logout"}, "Remove the device login for this host and disable tailnet access to Manager?")));
        panel.append(row);
      }
      panel.append(element("h3", "Manager access"), element("p", "Tailnet binding · " + data.binding));
      for (const url of data.listeners) panel.append(link(url, url), element("br"));
      if (connected && !data.listeners.length && data.binding === "configured") {
        panel.append(element("p", "Waiting for the address and port. Check that the host has a Tailscale interface and the port is available."));
      }
      if (data.binding === "paused") {
        panel.append(element("p", "The saved network, device or address is unavailable. Reconnect or explicitly bind the new profile."));
      }
      if (data.binding === "pending") {
        panel.append(element("p", "Waiting for registration through Manager. If you joined separately, select Bind to tailnet after connecting."));
      }
      if (data.can_manage) {
        if (!data.can_bind) {
          panel.append(element("p", "Direct binding is unavailable while using an HTTPS reverse proxy."));
        } else if ((connected && ["off", "paused", "pending"].includes(data.binding)) || (joining && data.binding === "off")) {
          panel.append(button("Bind to tailnet", () => change({op: "bind"},
            "Allow peers on this network to reach Manager sign-in over the encrypted tailnet? Keep your network ACLs restrictive.")));
        }
        if (data.binding !== "off") panel.append(button("Disable binding", () => request({op: "unbind"})));
      }
      panel.append(element("h3", "Peers (" + data.peers.length + ")"));
      for (const peer of data.peers) {
        const item = element("div", "", "row");
        item.append(element("span", [peer.dns || peer.name, peer.ip, peer.online ? "Online" : "Offline"].join(" · ")),
          button("Use for SSH", () => { close(); enroll(peer); }));
        panel.append(item);
      }
    }
    request();
  }
  return { open };
})();
