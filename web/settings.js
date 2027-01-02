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
          for (const app of team.applications) {
            const protectedRoles = Object.keys(app.roles || {}).filter(role => app.roles[role]);
            if (protectedRoles.length) apps.append(text(app.scope + " always requires verification for " + protectedRoles.join(", ") + ". The host sets this in the application profile."));
          }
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
  function teamCard(out, { api, el, text, box, btn }, dedicated = false) {
    const panel = box("card team-access");
    const status = text("");
    status.setAttribute("role", "status");
    const content = box("team-assignments");
    const reload = btn("Refresh access", () => load());
    const serviceRoles = [["Viewer", "viewer"], ["Auditor", "auditor"], ["Operator", "operator"]];
    const methods = {password:"PostgreSQL password",active_directory:"Active Directory",openldap:"OpenLDAP",google:"Google"};
    const tag = (value, warn = false) => el("span",value,"access-tag" + (warn ? " attention" : ""));
    const header = box("access-header",el("h2",dedicated ? "Permissions" : "Team access"),reload);
    let current = "people";
    let query = "";
    panel.append(header, status, content);
    out.append(panel);
    async function load(change) {
      reload.disabled = true;
      const showAccounts = content.querySelector(".access-accounts")?.open;
      content.replaceChildren();
      status.className = "";
      status.textContent = "Checking assignments…";
      try {
        const result = change && await api("team-access", change);
        const {accounts, targets, applications, bindings, authorization} = await api("team-access");
        targets.push(...applications);
        if (!panel.isConnected) return;
        const users = new Map(accounts.map(a => [a.id, a.username]));
        const enabled = new Set(accounts.filter(a => a.enabled).map(a => a.id));
        const panes = {};
        const switcher = box("access-views");
        switcher.setAttribute("role","group");
        switcher.setAttribute("aria-label","Access categories");
        function show(key) {
          current = key;
          for (const [name,{section,button}] of Object.entries(panes)) {
            section.hidden = name !== key;
            button.setAttribute("aria-pressed",String(name === key));
          }
        }
        function pane(key,label,count) {
          const section = el("section",null,"access-pane");
          section.setAttribute("aria-label",label);
          const button = btn("",()=>show(key));
          button.setAttribute("aria-label",label);
          button.append(el("span",label),el("span",String(count),"access-count"));
          switcher.append(button);
          content.append(section);
          panes[key] = {section, button};
          return section;
        }
        content.append(switcher);
        const people = pane("people","People and roles",accounts.length);
        const apps = pane("apps","Applications",applications.length);
        const groups = pane("groups","Directory groups",authorization.groups.length);
        const workloads = pane("workloads","Agents and services",authorization.workloads.length);
        const search = el("input");
        search.type = "search";
        search.placeholder = "Find a person, team, resource or role";
        search.setAttribute("aria-label","Filter accounts and assignments");
        search.value = query;
        const matches = [];
        const count = text("");
        const filter = () => {
          query = search.value;
          const term = query.trim().toLowerCase();
          let visible = 0;
          for (const {row, label, grant} of matches) {
            row.hidden = !label.toLowerCase().includes(term);
            if (grant && !row.hidden) visible++;
          }
          count.textContent = visible + " of " + bindings.length + (bindings.length === 1 ? " assignment" : " assignments");
        };
        search.oninput = filter;
        people.append(box("access-search",search,count));
        const directory = el("details",null,"access-accounts");
        directory.open = Boolean(showAccounts);
        directory.append(el("summary", "Accounts and sign-in access"));
        for (const a of accounts) {
          const action = a.enabled ? "Disable" : "Enable";
          const count = a.sessions + (a.sessions === 1 ? " active session" : " active sessions");
          const provider = methods[a.provider] || a.provider;
          const description = box("access-person",el("strong",a.username + " · " + (a.enabled ? count : "Disabled")));
          const badges = box("access-meta",tag(provider),tag(a.enabled ? "Enabled" : "Disabled",!a.enabled));
          const actions = box("access-actions");
          description.append(badges);
          const row = box("row", description,actions);
          matches.push({row,label:[a.username,provider,a.id].join(" ")});
          const factors = [];
          if (a.totp) factors.push("Authenticator");
          if (a.passkeys) factors.push(a.passkeys + (a.passkeys === 1 ? " passkey" : " passkeys"));
          badges.append(text(factors.join(" · ") || "No verification method"));
          if (a.mfa_required) badges.append(tag(factors.length ? "MFA required" : "Enrollment required", !factors.length));
          if (a.enabled) actions.append(btn("Sign out everywhere", () => {
            if (confirm("Sign " + a.username + " out of Manager and all managed products? They can sign in again with their existing roles.")) {
              load({op:"revoke_sessions",account:a.id});
            }
          }));
          actions.append(btn(action, () => {
            const effect = a.enabled ? "Sign out all active sessions" : "Restore existing roles";
            if (confirm(action + " " + a.username + "? " + effect + ".")) {
              load({op:"set_enabled",account:a.id,enabled:!a.enabled});
            }
          }));
          directory.append(row);
        }
        const assignments = box("access-list");
        const individual = box("access-editor", el("h3","Assign access"));
        people.append(directory,individual,el("h3","Current assignments"),assignments);
        if (!bindings.length) assignments.append(text("No assignments yet. Choose a person and a resource or application above."));
        if (!accounts.length) directory.append(text("Use the Manager team CLI on the host to create a password or directory account."));
        const productGrants = new Map();
        for (const g of bindings) {
          productGrants.set(g.scope,(productGrants.get(g.scope) || 0)+1);
        }
        apps.append(text("Manager selects a role at sign-in. Each product enforces the permissions of the matching local account."));
        if (!applications.length) apps.append(text("Register products in team-access.json on the Manager host to enable managed sign-in."));
        for (const app of applications) {
          const roles = Object.entries(app.roles);
          const item = box("access-item",box("access-header",el("strong",app.scope),
            tag((productGrants.get(app.scope) || 0) + " assigned")),text(new URL(app.redirect_uri).origin));
          const badges = box("row");
          for (const [role,mfa] of roles) badges.append(tag(role + (mfa ? " · MFA required" : "")));
          if (!roles.length) badges.append(tag("Sign-in only"));
          if (app.workloads) badges.append(tag("Workload checks available"));
          item.append(badges);
          apps.append(item);
        }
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
          const named = target?.application && Object.keys(target.roles).length > 0;
          const review = !target || (target.application && (named ? !Object.hasOwn(target.roles,g.product_role || "") : !!g.product_role));
          const row = box("row access-grant", text(label));
          if (review) row.append(tag("Needs review",true));
          if (!enabled.has(g.account)) row.append(tag("Disabled",true));
          if (target?.roles?.[g.product_role] === true) row.append(tag("MFA required"));
          const rule = authorization.groups.find(rule => rule.id === g.directory_rule);
          matches.push({row,label:label+" "+(rule?.group_key || ""),grant:true});
          if (g.directory_rule) {
            row.append(tag(rule ? methods[rule.provider] + " · " + rule.group_key : "Directory group"),
              btn("View groups",()=>show("groups")));
            assignments.append(row);
            continue;
          }
          row.append(tag("Direct"));
          if (named && enabled.has(g.account)) {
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
          assignments.append(row);
        }
        filter();
        function assignmentForm(isGroup) {
          const form = el("form", null, "access-form");
          function field(name, tag="select") {
            const label = el("label", name);
            const input = el(tag);
            input.setAttribute("aria-label", name);
            input.required = true;
            label.append(input);
            form.append(label);
            return input;
          }
          let source, group, user;
          if (isGroup) {
            source = field("Directory provider");
            for (const provider of authorization.providers) source.add(new Option(methods[provider], provider));
            group = field("Directory group", "input");
            group.maxLength = 1024;
            source.onchange = () => {
              group.placeholder = source.value === "google" ? "Workspace group ID" : "Full group DN";
            };
            source.onchange();
          } else {
            user = field("Team account");
            for (const a of accounts) if (a.enabled) user.add(new Option(a.username,a.id));
          }
          const team = field(isGroup ? "Group team ID" : "Team ID", "input");
          team.maxLength = 64;
          team.placeholder = "engineering";
          const resource = field(isGroup ? "Group resource or application" : "Resource or application");
          for (const t of targets) resource.add(new Option(t.scope, t.scope));
          const role = field(isGroup ? "Group role" : "Role");
          for (const [name, value] of serviceRoles) role.add(new Option(name, value));
          role.add(new Option("Member · sign-in only", "member"));
          const productRole = field(isGroup ? "Group product role" : "Product role");
          resource.onchange = () => {
            const target = targets[resource.selectedIndex];
            role.options[0].disabled = role.options[1].disabled = Boolean(target?.application);
            role.options[2].disabled = !target?.control;
            role.options[3].disabled = !target?.application;
            role.value = target?.application ? "member" : "viewer";
            productOptions(productRole, target);
            if (!productRole.disabled) {
              const placeholder = new Option("Choose a product role", "", true, true);
              placeholder.disabled = true;
              productRole.add(placeholder,0);
              productRole.value = "";
            }
            productRole.parentNode.hidden = productRole.disabled;
            role.parentNode.hidden = !productRole.disabled;
          };
          resource.onchange();
          const grant = el("button", isGroup ? "Map group" : "Assign role", "primary");
          grant.type = "submit";
          form.append(grant);
          form.onsubmit = event => {
            event.preventDefault();
            const target = targets[resource.selectedIndex];
            const who = isGroup ? methods[source.value] + " group " + group.value.trim() : users.get(user.value);
            const product_role = productRole.disabled ? null : productRole.value;
            if (!target || !who || !confirm("Assign " + (product_role || role.value) + " on " + target.scope +
              " to " + who + " in " + team.value + "?")) return;
            const assignment = {team:team.value,scope:target.scope,policy:target.policy,role:role.value,product_role};
            load(isGroup ? {...assignment,op:"map_group",provider:source.value,group:group.value.trim()} :
              {...assignment,op:"grant",account:user.value});
          };
          return form;
        }
        if (enabled.size && targets.length) individual.append(assignmentForm(false),
          text("Changing access signs the person out. Operators can control only services allowed by the host."));
        else individual.append(text("Add an enabled account and a local resource or application to assign roles."));
        const providers = authorization.providers;
        const info = authorization;
        const problem = info.groups.length && (info.stale || info.failures || info.conflicts || !providers.length);
        const lastCheck = info.checked_at ? new Date(info.checked_at).toLocaleString() : "Pending";
        if (problem) {
          panes.groups.button.classList.add("needs-review");
          switcher.after(box("access-warning",text("Directory access needs review. Check the refresh and conflicting mappings."),
            btn("Review groups",()=>show("groups"))));
        }
        if (providers.length || info.groups.length) {
          const summary = box("access-item",box("access-header",el("strong","Directory refresh"),
            tag(!providers.length ? "Readers disabled" : !info.groups.length ? "No mappings" :
              info.stale ? "Overdue" : !info.checked_at ? "Pending" : problem ? "Needs review" : "Checked",!!problem)));
          if (info.groups.length) {
            summary.append(text("Last check · " + lastCheck + "  ·  Failed scopes " + info.failures + "  ·  Conflicts " + info.conflicts));
            if (providers.length) summary.append(btn("Sync groups now", () => load({op:"sync_groups"})));
          }
          groups.append(summary);
        }
        if (providers.length && targets.length) {
          groups.append(box("access-editor", el("h3","Map a directory group"),assignmentForm(true),
            text("Only linked accounts receive roles. Direct grants take precedence. Conflicting group roles deny access.")));
          groups.append(text("Manager checks membership every minute. Group access expires after three minutes without a successful check."));
        } else if (!providers.length) groups.append(text("Configure a read-only group reader in team-access.json on the host, then restart Manager."));
        else groups.append(text("Add a resource or application to map a group."));
        for (const rule of info.groups) {
          const label = [methods[rule.provider],rule.group_key,rule.team,rule.scope,rule.product_role || rule.role].join(" · ");
          const item = box("row access-grant",text(label),tag(bindings.filter(b=>b.directory_rule===rule.id).length + " assigned"));
          if (!providers.includes(rule.provider)) item.append(tag("Reader disabled",true));
          item.append(btn("Remove mapping", () => {
            if (confirm("Remove " + label + " and end affected sessions?")) load({op:"unmap_group",id:rule.id});
          }));
          groups.append(item);
        }
        const gateways = applications.filter(a => a.workloads);
        if (authorization && (gateways.length || authorization.workloads.length)) {
          const section = workloads;
          section.append(text("Only registered certificates can request keys when Gateway requires Manager authorization. Local policy and human approvals still apply."));
          for (const w of authorization.workloads) {
            const label = [w.kind, w.agent, w.team, w.client_id, w.routes.join(", ")].join(" · ");
            const pin = el("details");
            pin.append(el("summary","Client certificate · SHA-256"),el("code",w.fingerprint));
            const item = box("access-item",box("access-header",el("strong",w.agent),tag(w.kind),
              tag(w.configured ? "Registered" : "Review Gateway profile",!w.configured)),
              text(w.team + " · " + w.client_id),box("row",...w.routes.map(route=>tag(route))),pin,
              btn("Revoke identity", () => {
                if (confirm("Revoke " + label + " and deny its next request?")) load({op:"revoke_workload",id:w.id});
              }));
            section.append(item);
          }
          if (gateways.length) {
            const form = el("form",null,"access-form");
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
            pin.placeholder = "64 hexadecimal characters";
            agent.pattern = "[a-z0-9][a-z0-9_\\-]{0,63}";
            agent.placeholder = "worker-01";
            const routes = input("Allowed routes (comma separated)");
            routes.placeholder = "read, create-ticket";
            routes.oninput = () => routes.setCustomValidity("");
            const submit = el("button","Register identity","primary");
            submit.type = "submit";
            form.append(submit);
            form.onsubmit = event => {
              event.preventDefault();
              const allowed = routes.value.split(",").map(r => r.trim());
              if (allowed.length > 128 || new Set(allowed).size !== allowed.length || allowed.some(r=>!/^[a-z0-9][a-z0-9_-]{0,63}$/.test(r))) {
                routes.setCustomValidity("Use up to 128 unique route names with lowercase letters, digits, hyphens or underscores. Start with a letter or digit.");
                routes.reportValidity();
                return;
              }
              if (confirm("Register " + agent.value + " on " + gateway.value + " for " + allowed.join(", ") + "?")) {
                load({op:"register_workload",client_id:gateway.value,team:team.value,kind:kind.value,
                  agent:agent.value,fingerprint:pin.value.toLowerCase(),routes:allowed});
              }
            };
            section.append(box("access-editor",el("h3","Register an identity"),form,
              text("Use the client certificate fingerprint and team configured for Gateway. Enable manager-workloads.required on the Gateway host to enforce these grants.")));
          }
        } else workloads.append(text("Enable workloads for a Gateway application in team-access.json on the Manager host, then restart Manager."));
        show(current);
        status.textContent = change?.op === "sync_groups" ? "Refresh complete · " + result.granted + " granted · " + result.revoked + " revoked · " + (result.renewed || 0) + " renewed" :
          change?.op === "map_group" ? "Mapping saved. Sync groups now or wait for the next refresh." : change ? "Access updated." : "";
      } catch (e) {
        status.className = "error";
        status.textContent = e.message === "409" ? "Refresh and check for conflicting assignments. Sign in again if your session is older than five minutes."
          : e.message === "400" ? "Check the selected team, role, directory group or certificate details. Refresh before trying again."
          : e.message === "401" ? "Sign in again as the owner to manage access."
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
  function access(out, helpers) {
    teamCard(out,helpers,true);
    policyCard(out,helpers);
  }
  return { render, access };
})();
