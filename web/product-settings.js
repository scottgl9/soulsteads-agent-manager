"use strict";
window.ManagerProductSettings = {
  render(out, { api, names }) {
    const el = (tag, text) => { const e = document.createElement(tag); if (text != null) e.textContent = text; return e; };
    const button = (label, fn) => { const b = el("button", label); b.type = "button"; b.onclick = fn; return b; };
    const section = el("div");
    const status = el("p", "Choose a machine and product, then inspect its host-granted settings.");
    status.setAttribute("role", "status");
    const node = el("select"), product = el("select"), form = el("div"), review = el("div");
    node.setAttribute("aria-label", "Settings machine"); product.setAttribute("aria-label", "Settings product");
    const label = (text, control) => { const l = el("label", text); l.append(control); return l; };
    let revision = null, ticket = null, generation = 0;
    const route = () => `product-config/${encodeURIComponent(node.value)}/${encodeURIComponent(product.value)}`;
    function clear() { generation++; revision = null; ticket = null; form.replaceChildren(); review.replaceChildren(); }
    node.onchange = product.onchange = clear;
    const controls = new Map();
    function renderFields(snapshot, editable) {
      form.replaceChildren(); controls.clear();
      if (!snapshot.fields.length) { form.append(el("p", "This product has no managed fields. Use its native setup for other settings.")); return; }
      for (const field of snapshot.fields) {
        const c = field.constraint, value = field.value; let input;
        if (c.kind === "choice") {
          input = el("select"); for (const option of c.options) { const o = el("option", option.label); o.value = option.id; input.append(o); } input.value = value.value;
        } else if (c.kind === "text-list") { input = el("textarea"); input.value = value.value.join("\n"); }
        else { input = el("input"); input.type = c.kind === "boolean" ? "checkbox" : c.kind === "integer" ? "number" : "text"; if (c.kind === "boolean") input.checked = value.value; else input.value = String(value.value); if (c.kind === "integer") { input.min = c.min; input.max = c.max; input.step = "1"; } }
        input.setAttribute("aria-label", field.label + (field.restart_required ? " (restart required)" : ""));
        input.disabled = !editable; controls.set(field.id, {field, input});
        const row = el("p"); row.append(label(field.label + (field.restart_required ? " (restart required) " : " "), input)); form.append(row);
      }
      if (!editable) { form.append(el("p", "This host grant permits inspection only.")); return; }
      form.append(button("Review changes", async () => {
        try {
          const changes = [];
          for (const {field, input} of controls.values()) {
            const c = field.constraint; let value;
            if (c.kind === "boolean") value = input.checked;
            else if (c.kind === "integer") { value = Number(input.value); if (!input.value || !Number.isSafeInteger(value) || value < c.min || value > c.max) throw Error("Check the integer range."); }
            else if (c.kind === "text-list") { value = input.value === "" ? [] : input.value.split("\n"); if (value.length > c.max_items || value.some(x => new TextEncoder().encode(x).length > c.max_item_bytes)) throw Error("Check the list limits."); }
            else { value = input.value; if (c.kind === "text") { const size = new TextEncoder().encode(value).length; if (size < c.min_bytes || size > c.max_bytes) throw Error("Check the text length."); } }
            if (JSON.stringify(value) !== JSON.stringify(field.value.value)) changes.push({field: field.id, value: {kind: field.value.kind, value}});
          }
          if (!changes.length) throw Error("Choose at least one change.");
          const selected = route(), current = generation;
          const result = await api(selected + "/preview", {revision, changes});
          if (current !== generation || selected !== route()) return;
          ticket = result.ticket; review.replaceChildren(el("h3", "Review settings"));
          for (const change of changes) { const previous = controls.get(change.field).field; const after = result.snapshot.fields.find(f => f.id === change.field); review.append(el("p", `${previous.label}: ${JSON.stringify(previous.value.value)} → ${JSON.stringify(after.value.value)}${previous.restart_required ? " (restart required)" : ""}`)); }
          review.append(button("Confirm and apply", async () => { const saved = ticket; ticket = null; review.replaceChildren(); try { const result = await api(route() + "/apply", {ticket: saved}); status.textContent = result.outcome === "applied" ? "Applied. Restart the product if required, then inspect again." : "Outcome unconfirmed. Inspect the host state before trying again."; clear(); } catch { status.textContent = "Outcome unconfirmed. Inspect the host state before trying again."; clear(); } }), button("Cancel", async () => { const saved = ticket; ticket = null; review.replaceChildren(); try { await api(route() + "/cancel", {ticket: saved}); status.textContent = "Review canceled."; } catch { status.textContent = "Review expired or could not be canceled."; } }));
          status.textContent = "Review the proposed values before confirming. The review expires in five minutes.";
        } catch (error) { status.textContent = error.message || "Could not review settings. Inspect again."; }
      }));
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
    section.append(el("p", "Only settings explicitly granted by the host are available. Credentials and host paths are never edited here. Other products use their native setup tools."), label("Machine ", node), label("Product ", product), button("Inspect", async () => {
      clear(); const selected = route(), current = generation; try { const result = await api(selected); if (current !== generation || selected !== route()) return; revision = result.revision; renderFields(result.snapshot, result.editable); status.textContent = "Current host settings loaded."; } catch { status.textContent = "Settings are unavailable. Check the machine, host grant, and Vault session, then inspect again."; }
    }), status, form, review, auditButton, audit);
    out.append(section);
    api("product-config/catalog").then(data => { for (const id of data.machines) { const o = el("option", id); o.value = id; node.append(o); } if (!data.machines.length) status.textContent = "No machines are enrolled. Use Setup to enroll one."; for (const id of data.products) { const o = el("option", names[id] || id); o.value = id; product.append(o); } }).catch(() => { status.textContent = "Could not load the settings catalog. Sign in and try again."; });
  }
};
