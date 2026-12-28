"use strict";
window.ManagerProductSettings = {
  render(out, { api, names, onApplied }) {
    const el = (tag, text) => { const e = document.createElement(tag); if (text != null) e.textContent = text; return e; };
    const button = (label, fn) => { const b = el("button", label); b.type = "button"; b.onclick = fn; return b; };
    const section = el("div");
    const status = el("p", "Choose a machine and product, then inspect its host-granted settings.");
    status.setAttribute("role", "status"); status.tabIndex = -1;
    const node = el("select"), product = el("select"), form = el("div"), review = el("div"), storage = el("div");
    form.className = "product-settings-form";
    review.className = "product-settings-review"; storage.className = "product-settings-storage";
    let storageView = null;
    node.setAttribute("aria-label", "Settings machine"); product.setAttribute("aria-label", "Settings product");
    const label = (text, control) => { const l = el("label", text); l.append(control); return l; };
    let revision = null, ticket = null, ticketRoute = null, generation = 0, reviewSequence = 0, selectedNode = "", selectedProduct = "";
    const controls = new Map();
    const controlValue = input => input.type === "checkbox" ? input.checked : input.value;
    const dirty = () => [...controls.values()].some(({input, initial}) => !input.disabled && controlValue(input) !== initial);
    const discard = () => !dirty() || window.confirm("Discard unsaved product settings changes?");
    const route = () => `product-config/${encodeURIComponent(node.value)}/${encodeURIComponent(product.value)}`;
    function clear() { storageView?.destroy(); storageView = null; storage.replaceChildren(); generation++; revision = null; form.inert = false; if (ticket && ticketRoute) void api(ticketRoute + "/cancel", {ticket}).catch(() => {}); ticket = null; ticketRoute = null; controls.clear(); form.replaceChildren(); review.replaceChildren(); }
    function selectTargetProducts() {
      const own = node.value === "@manager";
      for (const option of product.options) option.disabled = own ? option.value !== "manager" : option.value === "manager";
      if (own) product.value = "manager"; else if (product.value === "manager") product.value = "messaging";
    }
    function selectionChanged() { clear(); status.textContent = "Selection changed. Inspect to load the selected settings."; }
    node.onchange = () => { if (!discard()) { node.value = selectedNode; return; } selectionChanged(); selectTargetProducts(); selectedNode = node.value; selectedProduct = product.value; };
    product.onchange = () => { if (!discard()) { product.value = selectedProduct; return; } selectionChanged(); selectedProduct = product.value; };
    function renderFields(snapshot, editable) {
      form.replaceChildren(); controls.clear();
      if (!snapshot.fields.length) { form.append(el("p", "This product has no managed fields. Use its native setup for other settings.")); return; }
      form.append(el("h2", editable ? "Edit host settings" : "Host settings"));
      for (const field of snapshot.fields) {
        const c = field.constraint, value = field.value; let input;
        if (c.kind === "choice") {
          input = el("select"); for (const option of c.options) { const o = el("option", option.label); o.value = option.id; input.append(o); } input.value = value.value;
        } else if (c.kind === "text-list") { input = el("textarea"); input.value = value.value.join("\n"); }
        else { input = el("input"); input.type = c.kind === "boolean" ? "checkbox" : c.kind === "integer" ? "number" : "text"; if (c.kind === "boolean") input.checked = value.value; else input.value = String(value.value); if (c.kind === "integer") { input.min = c.min; input.max = c.max; input.step = "1"; } }
        input.setAttribute("aria-label", field.label + (field.restart_required ? " (restart required)" : ""));
        input.disabled = !editable;
        const row = el("div"), fieldLabel = el("label"), caption = el("span", field.label + (field.restart_required ? " (restart required)" : ""));
        row.className = "product-setting"; fieldLabel.className = c.kind === "boolean" ? "product-boolean" : "product-setting-label";
        fieldLabel.append(caption, input); row.append(fieldLabel);
        const help = c.kind === "integer" ? `Whole number from ${c.min} to ${c.max}.`
          : c.kind === "text" ? `Use ${c.min_bytes} to ${c.max_bytes} UTF-8 bytes.`
            : c.kind === "text-list" ? `One item per line; up to ${c.max_items} items, ${c.max_item_bytes} UTF-8 bytes each.` : "";
        let hint = null;
        if (help) { hint = el("p", help); hint.className = "product-setting-hint"; hint.id = `product-setting-hint-${controls.size}`; input.setAttribute("aria-describedby", hint.id); row.append(hint); }
        const error = el("p"); error.className = "product-setting-error"; error.id = `product-setting-error-${controls.size}`; error.hidden = true; error.setAttribute("role", "alert"); row.append(error);
        const clearError = () => {
          const wasInvalid = input.hasAttribute("aria-invalid");
          error.hidden = true; error.textContent = ""; input.removeAttribute("aria-invalid");
          if (hint) { hint.hidden = false; input.setAttribute("aria-describedby", hint.id); } else input.removeAttribute("aria-describedby");
          if (wasInvalid && !form.querySelector('[aria-invalid="true"]') && status.textContent === "Check the highlighted setting.") status.textContent = "Current host settings loaded.";
        };
        input.addEventListener("input", clearError); input.addEventListener("change", clearError);
        controls.set(field.id, {field, input, hint, error, initial: controlValue(input)}); form.append(row);
      }
      if (!editable) { form.append(el("p", "This host grant permits inspection only.")); return; }
      const reviewButton = button("Review changes", async () => {
        const selected = route(), current = generation, sequence = ++reviewSequence;
        try {
          const changes = [];
          for (const {field, input, hint, error} of controls.values()) {
            const c = field.constraint; let value;
            const invalid = message => { if (hint) hint.hidden = true; error.textContent = message; error.hidden = false; input.setAttribute("aria-describedby", error.id); input.setAttribute("aria-invalid", "true"); status.textContent = "Check the highlighted setting."; input.focus(); };
            if (c.kind === "boolean") value = input.checked;
            else if (c.kind === "integer") { value = Number(input.value); if (!input.value || !Number.isSafeInteger(value) || value < c.min || value > c.max) { invalid(`Enter a whole number from ${c.min} to ${c.max}.`); return; } }
            else if (c.kind === "text-list") { value = input.value === "" ? [] : input.value.split("\n"); if (value.length > c.max_items || value.some(x => new TextEncoder().encode(x).length > c.max_item_bytes)) { invalid(`Use up to ${c.max_items} lines, each at most ${c.max_item_bytes} UTF-8 bytes.`); return; } }
            else { value = input.value; if (c.kind === "text") { const size = new TextEncoder().encode(value).length; if (size < c.min_bytes || size > c.max_bytes) { invalid(`Use ${c.min_bytes} to ${c.max_bytes} UTF-8 bytes.`); return; } } }
            if (JSON.stringify(value) !== JSON.stringify(field.value.value)) changes.push({field: field.id, value: {kind: field.value.kind, value}});
          }
          if (!changes.length) throw Error("Choose at least one change.");
          form.inert = true; status.textContent = "Preparing review…";
          const result = await api(selected + "/preview", {revision, changes});
          if (current !== generation || selected !== route()) { void api(selected + "/cancel", {ticket: result.ticket}).catch(() => {}); return; }
          ticket = result.ticket; ticketRoute = selected; form.inert = true; const heading = el("h3", "Review settings"); heading.tabIndex = -1; review.replaceChildren(heading);
          for (const change of changes) { const previous = controls.get(change.field).field; const after = result.snapshot.fields.find(f => f.id === change.field); review.append(el("p", `${previous.label}: ${JSON.stringify(previous.value.value)} → ${JSON.stringify(after.value.value)}${previous.restart_required ? " (restart required)" : ""}`)); }
          if (changes.some(change => change.field === "listen_port")) review.append(el("p", "After restarting the product, update its observation port and any application binding in Settings so Manager reconnects to the new listener."));
          const actions = el("div"); actions.className = "product-review-actions";
          actions.append(button("Confirm and apply", async () => {
            const saved = ticket, hadFocus = review.contains(document.activeElement);
            ticket = null; review.replaceChildren(); status.textContent = "Applying reviewed settings…";
            if (hadFocus) status.focus();
            try {
              const result = await api(selected + "/apply", {ticket: saved});
              if (result.outcome === "applied" && selected.includes("%40manager/manager")) void onApplied();
              if (current !== generation || selected !== route()) return;
              status.textContent = result.outcome === "applied" ? (selected.includes("%40manager/manager") ? "Applied. Manager preferences take effect now. Inspect again to make another change." : "Applied. Restart the product if required, then inspect again.") : "Outcome unconfirmed. Inspect the host state before trying again.";
              clear();
            } catch {
              if (current !== generation || selected !== route()) return;
              status.textContent = "Outcome unconfirmed. Inspect the host state before trying again."; clear();
            }
          }), button("Cancel", async () => {
            const saved = ticket; ticket = null; form.inert = false; review.replaceChildren();
            status.textContent = "Canceling review…"; reviewButton.focus();
            try {
              await api(selected + "/cancel", {ticket: saved});
              if (current === generation && selected === route() && sequence === reviewSequence) status.textContent = "Review canceled.";
            } catch {
              if (current === generation && selected === route() && sequence === reviewSequence) status.textContent = "Review expired or could not be canceled.";
            }
          }));
          actions.firstElementChild.className = "primary"; review.append(actions);
          status.textContent = "Review the proposed values before confirming. The review expires in five minutes."; heading.focus({preventScroll:true}); review.scrollIntoView({block:"start", behavior:"instant"});
        } catch (error) { if (current !== generation || selected !== route()) return; form.inert = false; status.textContent = error.message || "Could not review settings. Inspect again."; }
      });
      reviewButton.className = "primary"; form.append(reviewButton);
    }
    const audit = el("div");
    const auditButton = button("View settings audit", async () => {
      try {
        const entries = await api("product-config/audit");
        audit.replaceChildren(el("h3", "Recent settings audit"));
        if (!entries.length) audit.append(el("p", "No settings attempts recorded."));
        for (const entry of entries.slice().reverse()) audit.append(el("p", `${new Date(entry.time_unix * 1000).toLocaleString()} · ${entry.node} · ${entry.product} · ${entry.source} · ${entry.outcome}`));
      } catch { status.textContent = "Could not read the settings audit."; }
    });
    function mountStorage(selected, current, snapshot) {
      if (!window.SoulsteadsConfigStorage || !snapshot.fields.length) return;
      const stable = () => { if (current !== generation || selected !== route()) throw Error("Settings target changed."); };
      const labels = Object.fromEntries(snapshot.fields.map(field => [field.id, field.label]));
      storageView = window.SoulsteadsConfigStorage.mount(storage, {
        product: product.value, labels,
        async status() { stable(); return api(selected + "/storage"); },
        async preview(intent) {
          stable();
          if (dirty()) { const error = Error("Unsaved product settings"); error.publicMessage = "Review or discard unsaved product settings before changing settings storage."; throw error; }
          try { return await api(selected + "/storage/preview", intent); }
          catch (error) { if (error.message === "409") error.publicMessage = "Could not review storage. Check the connection and refresh status. Resolve conflicting changes with Use stored copy or Publish local copy."; throw error; }
        },
        async cancel(ticket) { return api(selected + "/storage/cancel", {ticket}); },
        async apply(ticket) {
          stable(); if (dirty()) { const error = Error("Unsaved product settings"); error.publicMessage = "Review or discard unsaved product settings before changing settings storage."; throw error; } const result = await api(selected + "/storage/apply", {ticket});
          if (result.outcome !== "applied") { const error = Error("Settings result unconfirmed"); error.publicMessage = "Storage or host settings may have changed. Inspect both copies before retrying."; throw error; }
          return result.status;
        },
        async onSaved() {
          if (selected.includes("%40manager/manager")) void onApplied();
          try { const result = await api(selected); stable(); if (dirty()) { status.textContent = "Settings storage changed. Copy your unsaved edits, then inspect again before reviewing them."; return; } revision = result.revision; renderFields(result.snapshot, result.editable); }
          catch { status.textContent = "Settings changed. Inspect again before editing."; }
        },
      });
    }
    const selectors = el("div"); selectors.className = "product-settings-selectors";
    selectors.append(label("Machine", node), label("Product", product), button("Inspect", async () => {
      if (!discard()) return;
      clear(); status.textContent = "Inspecting the selected settings…"; const selected = route(), current = generation; try { const result = await api(selected); if (current !== generation || selected !== route()) return; revision = result.revision; renderFields(result.snapshot, result.editable); mountStorage(selected, current, result.snapshot); status.textContent = "Current host settings loaded."; } catch (error) { if (current !== generation || selected !== route()) return; status.textContent = "Settings are unavailable. Check the machine connection and Vault session, then inspect again."; if (error.message === "503" && node.value !== "@manager") { const name = product.selectedOptions[0]?.textContent || product.value; const guide = el("a", `Prepare a ${name} settings grant on the owning host`); guide.href = "https://github.com/soulsteads/soulsteads-agent-manager/blob/main/docs/product-settings.md#prepare-a-product-settings-grant-on-the-owning-host"; guide.target = "_blank"; guide.rel = "noopener noreferrer"; status.append(` If the host grant is missing, preview and confirm a narrow ${name} settings grant on that host. `, guide); } }
    }));
    section.append(el("p", "Manager preferences are available directly. Other product settings need a grant from the host. Credentials and host paths are never edited here."), selectors, status, form, review, storage, auditButton, audit);
    out.append(section);
    api("product-config/catalog").then(data => { for (const id of ["@manager", ...data.machines]) { const o = el("option", id === "@manager" ? "This Manager" : id); o.value = id; node.append(o); }  for (const id of data.products) { const o = el("option", names[id] || id); o.value = id; product.append(o); } selectTargetProducts(); selectedNode = node.value; selectedProduct = product.value; }).catch(() => { status.textContent = "Could not load the settings catalog. Sign in and try again."; });
    clear.dirty = dirty;
    return clear;
  }
};
