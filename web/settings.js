"use strict";
window.ManagerSettings = (() => {
  function render(out, { api, el, text, box, btn }) {
    const card = box("card");
    const intro = text("Edit the console inventory or a local machine policy. Remote machine policies remain on their owning machines. Keep these files private; do not put passwords in them.");
    const label = el("label", "Settings document");
    const select = el("select");
    label.append(select);
    const editorLabel = el("label", "Configuration (TOML)");
    const editor = el("textarea");
    editor.rows = 20;
    editor.spellcheck = false;
    editor.style.width = "100%";
    editorLabel.append(editor);
    const status = el("p");
    status.setAttribute("role", "status");
    const save = btn("Save settings", async () => {
      save.disabled = true;
      editor.disabled = true;
      select.disabled = true;
      reload.disabled = true;
      status.textContent = "Validating and saving…";
      try {
        await api("settings", { name: select.value, revision, text: editor.value });
        const saved = await api("settings/" + encodeURIComponent(select.value));
        revision = saved.revision;
        original = saved.text;
        status.textContent = select.value === "fleet" ? "Saved. Restart Manager after pending actions finish to load inventory and application changes." : "Saved. Refresh inventory to read the updated local policy.";
      } catch (error) { status.textContent = error.message; }
      finally { save.disabled = false; editor.disabled = false; select.disabled = false; reload.disabled = false; }
    }, "primary");
    const reload = btn("Reload document", () => load());
    let revision = "", original = "";
    const dirty = () => card.isConnected && editor.value !== original;
    async function load() {
      if (editor.value !== original && !window.confirm("Discard unsaved changes?")) return false;
      save.disabled = true;
      select.disabled = true;
      editor.disabled = true;
      try {
        const doc = await api("settings/" + encodeURIComponent(select.value));
        if (!card.isConnected) return false;
        editor.value = original = doc.text;
        revision = doc.revision;
        status.textContent = "Loaded. Saving validates the complete configuration and checks for changes since it was loaded.";
        return true;
      } catch { status.textContent = "Could not load this private settings file. Check its ownership and permissions."; return false; }
      finally { save.disabled = !revision; select.disabled = false; editor.disabled = false; }
    }
    let selected = "fleet";
    select.onchange = async () => {
      const next = select.value;
      if (await load()) selected = next;
      else select.value = selected;
    };
    card.append(intro, label, editorLabel, box("row", save, reload), status);
    out.append(card);
    save.disabled = true;
    api("settings").then(async names => {
      if (!card.isConnected) return;
      for (const name of names) select.add(new Option(name === "fleet" ? "Inventory and applications" : `Local machine: ${name.slice(5)}`, name));
      await load();
    }).catch(() => { status.textContent = "Could not load settings. Sign in with an owner account and try again."; });
    return dirty;
  }
  return { render };
})();
