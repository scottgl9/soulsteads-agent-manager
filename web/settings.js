"use strict";
window.ManagerSettings = (() => {
  function policyCard(out, {api,el,text,box,btn,teamAccess,accountChanged}) {
    const body = el("div");
    const status = text("");
    status.setAttribute("role","status");
    const card = box("card mfa-policy", el("h2","Required verification"),
      text("Require an authenticator or a passkey before access. Anyone without a method will enroll at the next sign-in."),body,status);
    out.append(card);
    async function load() {
      status.textContent = "Loading policy…";
      try {
        const state = await api("owner/mfa-policy");
        const team = teamAccess ? await api("team-access") : null;
        if (!card.isConnected) return;
        const policy = state.policy;
        const fields = [];
        function toggle(parent, label, group, value) {
          const line = el("label");
          const input = el("input");
          input.type = "checkbox";
          input.checked = group === "owner" ? policy.owner : policy[group].includes(value);
          line.append(input, document.createTextNode(label));
          fields.push({input,group,value});
          parent.append(line);
        }
        toggle(body,"Manager owner","owner");
        if (team) {
          const roles = el("fieldset");
          roles.append(el("legend","Team roles"));
          for (const role of ["operator","auditor","viewer","member"]) {
            toggle(roles,role === "member" ? "All application members" : role[0].toUpperCase()+role.slice(1)+"s","roles",role);
          }
          body.append(roles);
          const apps = el("fieldset");
          apps.append(el("legend","Protected applications"),text("Require verification for every member, including future assignments."));
          for (const app of team.applications) toggle(apps, app.scope,"applications",app.scope.slice(4));
          if (team.applications.length) body.append(apps);
          const people = el("details");
          people.append(el("summary","Application administrators and purchase approvers"),
            text("Mark people who hold these roles in your products. These settings require verification without granting product permissions. Protect the entire application to cover future role changes."));
          for (const person of team.accounts) {
            const row = box("row",el("strong",person.username));
            toggle(row,"Administrator · "+person.username,"administrators",person.id);
            toggle(row,"Purchase approver · "+person.username,"purchase_approvers",person.id);
            people.append(row);
          }
          body.append(people);
        }
        const save = btn("Save verification policy",async () => {
          if (!confirm("Save this policy and end all Manager and managed product sessions?")) return;
          save.disabled = true;
          const next = structuredClone(policy);
          for (const {input,group,value} of fields) {
            if (group === "owner") next.owner = input.checked;
            else {
              next[group] = next[group].filter(id=>id!==value);
              if (input.checked) next[group].push(value);
            }
          }
          try {
            const result = await api("owner/mfa-policy",{revision:state.revision,policy:next});
            if (result.changed) accountChanged("Verification policy saved. Sign in again.");
            else status.textContent = "The policy is unchanged.";
          } catch (error) {
            status.textContent = error.message === "409" ? "Sign in again to review the current policy before saving."
              : "Could not save the policy. Check the selected accounts and applications.";
          } finally { save.disabled = false; }
        },"primary");
        body.append(save);
        status.textContent = "";
      } catch { status.textContent = "Could not load the policy. Check the team database and try again."; }
    }
    body.append(btn("Manage verification policy",()=>{body.replaceChildren();load();}));
  }
  function teamCard(out, { api, el, text, box, btn }) {
    const panel = box("card team-access");
    const status = text("");
    status.setAttribute("role", "status");
    const content = box("team-assignments");
    const reload = btn("Refresh access", () => load());
    const serviceRoles = [["Viewer", "viewer"], ["Auditor", "auditor"], ["Operator", "operator"]];
    panel.append(el("h2", "Team access"),
      text("Assign one role per person and resource. Viewers can check status. Auditors also see team actions. Operators can control approved services."),
      text("Use the Manager team CLI to create accounts. Changing an assignment signs that person out."), content, status, reload);
    out.append(panel);
    async function load(change) {
      reload.disabled = true;
      const showAccounts = content.querySelector("details")?.open;
      content.replaceChildren();
      status.textContent = "Checking assignments…";
      try {
        if (change) await api("team-access", change);
        const {accounts, targets, applications, bindings, authorization} = await api("team-access");
        targets.push(...applications);
        if (!panel.isConnected) return;
        const users = new Map(accounts.map(a => [a.id, a.username]));
        const enabled = new Set(accounts.filter(a => a.enabled).map(a => a.id));
        const directory = el("details");
        directory.open = Boolean(showAccounts);
        directory.append(el("summary", "Accounts and sign-in access"));
        for (const a of accounts) {
          const action = a.enabled ? "Disable" : "Enable";
          const count = a.sessions + (a.sessions === 1 ? " active session" : " active sessions");
          const row = box("row", text(a.username + " · " + (a.enabled ? count : "Disabled")));
          const methods = [];
          if (a.totp) methods.push("Authenticator");
          if (a.passkeys) methods.push(a.passkeys + (a.passkeys === 1 ? " passkey" : " passkeys"));
          row.append(text(methods.join(" · ") || "No Manager factors enrolled"));
          if (a.mfa_required) row.append(text(methods.length ? "MFA required" : "Enrollment required"));
          if (a.enabled) row.append(btn("Sign out everywhere", () => {
            if (confirm("Sign " + a.username + " out of Manager and all managed products? They can sign in again with their existing roles.")) {
              load({op:"revoke_sessions",account:a.id});
            }
          }));
          row.append(btn(action, () => {
            const effect = a.enabled ? "Sign out all active sessions" : "Restore existing roles";
            if (confirm(action + " " + a.username + "? " + effect + ".")) {
              load({op:"set_enabled",account:a.id,enabled:!a.enabled});
            }
          }));
          directory.append(row);
        }
        content.append(directory);
        const productOptions = (select, target) => {
          select.replaceChildren();
          for (const [key, mfa] of Object.entries(target?.roles || {})) {
            select.add(new Option(key + (mfa ? " · MFA required" : ""), key));
          }
          select.disabled = !select.options.length;
        };
        for (const g of bindings) {
          const target = targets.find(t => t.scope === g.scope && t.policy === g.policy);
          const label = [users.get(g.account), g.team, g.scope, g.product_role || g.role].join(" · ");
          const row = box("row", text(label + (target ? "" : " · Needs review")));
          if (g.directory_rule) {
            const rule = authorization.groups.find(rule => rule.id === g.directory_rule);
            row.append(text("From " + (rule ? rule.provider + " · " + rule.group_key : "directory")));
            content.append(row);
            continue;
          }
          if (target?.application && Object.keys(target.roles || {}).length && enabled.has(g.account)) {
            const select = el("select");
            select.setAttribute("aria-label", "New product role for " + label);
            productOptions(select, target);
            select.value = g.product_role || "";
            const apply = btn("Change product role", () => {
              if (confirm("Replace " + label + " with " + select.value + " and end this person's sessions?")) {
                load({op:"set_product_role",binding:g.id,product_role:select.value});
              }
            });
            apply.disabled = true;
            select.onchange = () => { apply.disabled = !select.value || select.value === g.product_role; };
            row.append(select, apply);
          }
          if (target && !target.application && enabled.has(g.account)) {
            const select = el("select");
            select.setAttribute("aria-label", "New role for " + label);
            for (const [name, value] of serviceRoles) {
              if (value !== "operator" || target.control) select.add(new Option(name, value));
            }
            select.value = g.role;
            const apply = btn("Change role", () => {
              if (confirm("Change " + label + " to " + select.value + "? This signs the person out everywhere.")) {
                load({op:"set_role",binding:g.id,role:select.value});
              }
            });
            apply.disabled = true;
            select.onchange = () => { apply.disabled = select.value === g.role; };
            row.append(select, apply);
          }
          row.append(btn("Revoke", () => {
            if (confirm("Revoke " + label + "?")) load({op: "revoke", binding:g.id});
          }));
          content.append(row);
        }
        const form = el("form", null, "row");
        function field(name, tag="select") {
          const label = el("label", name);
          const input = el(tag);
          input.setAttribute("aria-label", name);
          input.required = true;
          label.append(input);
          form.append(label);
          return input;
        }
        const providers = authorization?.providers || [];
        const source = field("Assign to");
        source.add(new Option("Individual account", "individual"));
        for (const provider of providers) source.add(new Option(provider + " group", provider));
        source.parentNode.hidden = !providers.length;
        const group = field("Directory group", "input");
        group.maxLength = 1024;
        const user = field("Team account");
        for (const a of accounts) if (a.enabled) user.add(new Option(a.username,a.id));
        const team = field("Team ID", "input");
        team.maxLength = 64;
        team.placeholder = "engineering";
        const resource = field("Resource or application");
        for (const t of targets) resource.add(new Option(t.scope, t.scope));
        const role = field("Role");
        for (const [name, value] of serviceRoles) role.add(new Option(name, value));
        role.add(new Option("Member · sign-in only", "member"));
        const productRole = field("Product role");
        resource.onchange = () => {
          const target = targets[resource.selectedIndex];
          role.options[0].disabled = role.options[1].disabled = Boolean(target?.application);
          role.options[2].disabled = !target?.control;
          role.options[3].disabled = !target?.application;
          role.value = target?.application ? "member" : "viewer";
          productOptions(productRole, target);
          productRole.parentNode.hidden = productRole.disabled;
          role.parentNode.hidden = !productRole.disabled;
        };
        resource.onchange();
        const grant = el("button", "Assign role", "primary");
        source.onchange = () => {
          group.disabled = source.value === "individual";
          user.disabled = !group.disabled;
          group.parentNode.hidden = group.disabled;
          user.parentNode.hidden = user.disabled;
          group.placeholder = source.value === "google" ? "Workspace group ID" : "Full group DN";
          grant.textContent = group.disabled ? "Assign role" : "Map group";
        };
        source.onchange();
        grant.type = "submit";
        form.append(grant);
        form.onsubmit = event => {
          event.preventDefault();
          const target = targets[resource.selectedIndex];
          const who = user.disabled ? source.value + " group " + group.value.trim() : users.get(user.value);
          const product_role = productRole.disabled ? null : productRole.value;
          if (!target || !who || !confirm("Assign " + (product_role || role.value) + " on " + target.scope +
            " to " + who + " in " + team.value + "?")) return;
          const assignment = {team:team.value,scope:target.scope,policy:target.policy,role:role.value,product_role};
          load(user.disabled ? {...assignment,op:"map_group",provider:source.value,group:group.value.trim()} :
            {...assignment,op:"grant",account:user.value});
        };
        if ((user.options.length || providers.length) && targets.length) content.append(form);
        else content.append(text("Add an enabled account and a local resource or application to assign roles."));
        if (authorization && (providers.length || authorization.groups.length)) {
          const info = authorization;
          const section = box("card", el("h3","Directory groups"),
            text("Refresh runs every minute. Direct assignments take precedence. Conflicting group assignments deny access."));
          for (const rule of info.groups) {
            const label = [rule.provider, rule.group_key, rule.team, rule.scope, rule.product_role || rule.role].join(" · ");
            section.append(box("row", text(label), btn("Remove mapping", () => {
              if (confirm("Remove " + label + " and end affected sessions?")) load({op:"unmap_group",id:rule.id});
            })));
          }
          section.append(text("Last refresh · " + (info.checked_at || "Pending") + " · Failed scopes " +
            info.failures + " · Conflicting grants " + info.conflicts), btn("Sync groups now", () => load({op:"sync_groups"})));
          content.append(section);
        }
        const gateways = applications.filter(a => a.workloads);
        if (authorization && (gateways.length || authorization.workloads.length)) {
          const section = box("card",el("h3","Agents and services"),
            text("Register a Gateway mTLS certificate and the exact routes it can use. Gateway policy and approvals still apply."));
          for (const w of authorization.workloads) {
            const label = [w.kind, w.agent, w.team, w.client_id, w.routes.join(", ")].join(" · ");
            section.append(box("row",text(label),el("code",w.fingerprint),btn("Revoke identity", () => {
              if (confirm("Revoke " + label + " and deny its next request?")) load({op:"revoke_workload",id:w.id});
            })));
          }
          if (gateways.length) {
            const form = el("form",null,"row");
            const input = (caption, choices) => {
              const field = el(choices ? "select" : "input");
              field.required = true;
              field.setAttribute("aria-label",caption);
              for (const item of choices || []) field.add(new Option(item,item));
              const label = el("label",caption);
              label.append(field);
              form.append(label);
              return field;
            };
            const gateway = input("Gateway client",gateways.map(a => a.scope.slice(4)));
            const team = input("Workload team");
            const kind = input("Identity type",["agent","service"]);
            const agent = input("Gateway workload name");
            const pin = input("Certificate fingerprint (SHA-256)");
            pin.pattern = "[a-fA-F0-9]{64}";
            const routes = input("Allowed routes (comma separated)");
            const submit = el("button","Register identity","primary");
            submit.type = "submit";
            form.append(submit);
            form.onsubmit = event => {
              event.preventDefault();
              const allowed = routes.value.split(",").map(r => r.trim());
              if (confirm("Register " + agent.value + " on " + gateway.value + " for " + allowed.join(", ") + "?")) {
                load({op:"register_workload",client_id:gateway.value,team:team.value,kind:kind.value,
                  agent:agent.value,fingerprint:pin.value.toLowerCase(),routes:allowed});
              }
            };
            section.append(form);
          }
          content.append(section);
        }
        status.textContent = change ? "Access updated." : "";
      } catch (e) {
        status.textContent = e.message === "409" ? "Sign in again if your session is older than five minutes. Access changed or assignments conflict. Refresh and check the current roles."
          : "Could not verify access. Refresh before making another change.";
      } finally { reload.disabled = false; }
    }
    load();
  }
  function render(out, { teamAccess, api, el, text, box, btn, openProductSettings, accountChanged }) {
    const card = box("card settings-advanced");
    const intro = text("Edit the console inventory or a local machine policy. Remote machine policies remain on their owning machines. Keep these files private; do not put passwords in them.");
    const label = el("label", "Settings document");
    const select = el("select");
    select.setAttribute("aria-label", "Settings document");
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
    const advanced = el("details");
    advanced.append(el("summary", "Advanced: edit configuration"), intro, label, editorLabel, box("row", save, reload), status);
    card.append(advanced);
    const portCard = box("card settings-port");
    const portLabel = el("label", "New listener port");
    const port = el("input");
    port.type = "number";
    port.min = "1";
    port.max = "65535";
    port.value = location.port || "7810";
    portLabel.append(port);
    const plan = el("div");
    plan.setAttribute("aria-live", "polite");
    const review = btn("Review port change", async () => {
      plan.replaceChildren();
      if (!port.checkValidity()) { port.reportValidity(); return; }
      review.disabled = true;
      try {
        const result = await api("settings/port/" + encodeURIComponent(port.value));
        const steps = el("ol");
        for (const step of result.steps) steps.append(el("li", step));
        plan.append(text(`New local address: ${result.address}`), steps,
          text("For host-specific instructions, see the service guide. Terminal: soulsteads-agent-manager settings-port-plan --port " + result.port));
        const link = el("a", "Open service guide");
        link.href = "https://github.com/soulsteads/soulsteads-agent-manager/blob/main/docs/service.md#change-the-console-port";
        link.target = "_blank";
        link.rel = "noopener noreferrer";
        plan.append(link);
      } catch { plan.append(text("Could not prepare the port checklist. Check the port and try again.")); }
      finally { review.disabled = false; }
    });
    portCard.append(el("h2", "Listener port"), text("Prepare a host-side change to the console address. Manager will not change or restart your service automatically."), portLabel, review, plan);
    const account = box("card");
    const accountForm = el("form");
    const accountStatus = el("p");
    accountStatus.setAttribute("role", "status");
    function field(labelText, type, autocomplete) {
      const label = el("label", labelText);
      const input = el("input");
      input.type = type; input.autocomplete = autocomplete; input.required = true;
      input.maxLength = type === "password" ? 512 : 48;
      label.append(input);
      accountForm.append(label);
      return input;
    }
    const username = field("New username", "text", "username");
    const currentPassword = field("Current password", "password", "current-password");
    const newPassword = field("New password", "password", "new-password");
    const repeatPassword = field("Repeat new password", "password", "new-password");
    const updateAccount = el("button", "Change owner account");
    updateAccount.type = "submit";
    accountForm.append(updateAccount, accountStatus);
    accountForm.onsubmit = async event => {
      event.preventDefault();
      if (newPassword.value !== repeatPassword.value) {
        accountStatus.textContent = "New passwords do not match.";
        return;
      }
      updateAccount.disabled = true;
      accountStatus.textContent = "Updating owner account…";
      try {
        await api("owner/change", { username: username.value,
          current_password: currentPassword.value, new_password: newPassword.value });
        accountForm.reset();
        accountChanged();
      } catch {
        accountStatus.textContent = "Could not confirm the change. Check the details, or try signing in with the new credentials.";
      } finally {
        currentPassword.value = newPassword.value = repeatPassword.value = "";
        updateAccount.disabled = false;
      }
    };
    account.append(el("h2", "Owner account"),
      text("Change your username and password. All sessions will need to sign in again."), accountForm);
    out.append(account);
    window.ManagerFactors?.settings(out, action => api("owner/factors", action), accountChanged);
    policyCard(out,{api,el,text,box,btn,teamAccess,accountChanged});
    if (teamAccess) teamCard(out, {api, el, text, box, btn});
    out.append(box("card", el("h2", "Product and service settings"),
      text("To inspect or change settings for an enrolled product, open Product settings. Host approval is required for product settings."),
      btn("Open product settings", openProductSettings)));
    window.ManagerSettingsGuided.render(out, { api, el, text, box, btn, dirty,
      refresh: async name => { if (select.value === name) await load(); } });
    out.append(card, portCard);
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
