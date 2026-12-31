"use strict";
(() => {
  const byId = id => document.getElementById(id);
  let token = "", generation = 0;
  const https = location.protocol === "https:";
  const parameters = new URLSearchParams(location.search);
  if (byId("google")) byId("google").href = "/auth/google/start" + location.search;
  function element(tag, text, cls) {
    const node = document.createElement(tag);
    if (text) node.textContent = text;
    if (cls) node.className = cls;
    return node;
  }
  function clear(message) {
    generation++;
    token = "";
    byId("resources").replaceChildren();
    byId("team-security").replaceChildren();
    byId("account").textContent = byId("message").textContent = "";
    byId("team-workspace").hidden = true;
    byId("login").hidden = false;
    byId("problem").textContent = message;
    byId("password").value = "";
  }
  async function send(body, login = false) {
    const active = token;
    const response = await fetch(login === "verify" ? "/api/team/verify" : login ? "/api/team/login" : "/api/team", {
      method: "POST", cache: "no-store", redirect: "error", credentials: https ? "same-origin" : "omit",
      headers: {"Content-Type":"application/json", ...(login || https ? {} : {Authorization:"Bearer " + active})},
      body: JSON.stringify(body),
    });
    if (!response.ok) {
      if (!login && body.op !== "factors" && response.status === 401 && active === token) clear("Your access changed or expired. Sign in again.");
      throw new Error(String(response.status));
    }
    return response.json();
  }
  function card(assignment) {
    const {id: binding, scope, team, role} = assignment;
    const node = element("article", "", "card");
    const head = element("div", "", "row");
    head.append(element("span", team, "kicker"), element("span", assignment.product_role || role, "badge"));
    const detail = element("div", "", "team-detail");
    const source = assignment.from_group ? "Directory group" : "Direct assignment";
    const summary = element("p", source + (assignment.role_mfa ? " · MFA required by role" : ""), "access-source");
    const status = element("p");
    status.setAttribute("role", "status");
    const buttons = element("div", "", "row");
    function button(label, action) {
      const button = element("button", label);
      button.onclick = async () => {
        for (const sibling of buttons.children) sibling.disabled = true;
        status.textContent = "Checking…";
        try {
          await action();
        } catch (error) {
          status.textContent = error.message === "404" ? "Resource unavailable. Ask your owner to review the assignment."
            : "Could not complete this request. Refresh to check current access.";
        } finally {
          for (const sibling of buttons.children) sibling.disabled = false;
        }
      };
      buttons.append(button);
    }
    function controls() {
      buttons.replaceChildren();
      button("Check status", inspect);
      if (role === "auditor") button("View activity", async () => {
        const {events} = await send({op:"history", binding});
        detail.replaceChildren();
        for (const event of events) {
          detail.append(element("p", new Date(event.time * 1000).toLocaleString() + " · " +
            event.action + " · " + event.outcome + " · " + event.actor));
        }
        status.textContent = events.length ? "Recent team actions" : "No recorded team actions.";
      });
    }
    async function inspect() {
      controls();
      detail.replaceChildren();
      const info = await send({op:"inspect", binding});
      status.textContent = "";
      detail.append(element("p", [info.kind, info.service ? "Service " + info.service : "",
        info.presence === "unconfigured" ? "" : "Path " + info.presence,
        info.listening == null ? "" : info.listening ? "Listening" : "No listener"].filter(Boolean).join(" · ")));
      for (const action of info.actions || []) {
        button(action[0].toUpperCase() + action.slice(1), async () => {
          if (!confirm("Confirm " + action + " for " + scope + "? This can interrupt other users.")) {
            status.textContent = "";
            return;
          }
          controls();
          detail.replaceChildren();
          try {
            const result = await send({op:"control", action, binding, revision:info.revision, ticket:window.managerRequestId()});
            status.textContent = "Action " + result.outcome + ". Check status before another change.";
          } catch {
            status.textContent = "Outcome unconfirmed. Check status before retrying.";
          }
        });
      }
    }
    if (role === "member") {
      const origin = assignment.origin;
      if (origin && parameters.get("client_id") === scope.slice(4)) {
        const fields = assignment.product_role ? "account ID, team and role (" + assignment.product_role + ")" : "account ID and team";
        detail.append(element("p", "Share your " + fields + " with " + origin + "."));
        button("Continue to " + origin, async () => {
          const request = Object.fromEntries(parameters);
          const { redirect } = await send({ op: "authorize", binding, request });
          if (new URL(redirect).origin !== origin) throw new Error("Invalid callback");
          location.replace(redirect);
        });
      } else {
        detail.append(element("p", origin ? "Start sign-in from " + origin + "." : "Ask the owner to review this application."));
      }
    } else controls();
    node.append(head, element("h2", scope), summary, detail, buttons, status);
    return node;
  }
  async function refresh() {
    const pending = ++generation;
    byId("resources").replaceChildren();
    const result = await send({op:"session"});
    if (pending !== generation) return;
    byId("login").hidden = true;
    byId("team-workspace").hidden = false;
    byId("account").textContent = result.username;
    byId("team-security").replaceChildren();
    window.ManagerFactors.settings(byId("team-security"), action => send({op:"factors",action}), clear);
    byId("message").textContent = parameters.has("client_id") &&
      !result.assignments.some(a => a.origin && a.scope === "app:" + parameters.get("client_id"))
      ? "You do not have sign-in access to this application." : "";
    byId("resources").replaceChildren(...result.assignments.map(card));
  }
  const verify = body => send(body,"verify");
  const keyLogin = byId("passkey-login");
  keyLogin.hidden = document.body.dataset.passkeys !== "yes" || !window.ManagerFactors.supported;
  keyLogin.onclick = () => login(true);
  byId("signin").onsubmit = event => { event.preventDefault(); login(false); };
  async function login(useKey) {
    if (byId("submit").disabled) return;
    const username = byId("username").value.trim();
    if (!username) { byId("username").reportValidity(); return; }
    byId("problem").textContent = "Signing in…";
    byId("submit").disabled = true;
    try {
      const request = useKey ? verify({op:"passkey",username})
        : send({username,password:byId("password").value},true);
      byId("password").value = "";
      const reply = await window.ManagerFactors.complete(await request,verify);
      if (reply.changed) return clear(window.ManagerFactors.enrolled);
      token = reply.session || "";
      await refresh();
    } catch (error) {
      clear(error.message === "cancelled" || error.name === "NotAllowedError" ? "Verification cancelled or expired. Sign in again."
        : error.message === "401" ? "Sign-in failed. Check your credentials, verification method and assignment."
        : error.message === "429" ? "Too many attempts. Try again in a minute." : "Team sign-in is unavailable.");
    } finally {
      byId("submit").disabled = false;
    }
  }
  byId("refresh").onclick = () => refresh().catch(() => {
    byId("message").textContent = "Could not verify access. Try refreshing again.";
  });
  byId("exit").onclick = async () => {
    byId("submit").disabled = true;
    const request = send({op:"logout"});
    clear("");
    try { await request; } catch {
      byId("problem").textContent = "Server sign-out could not be confirmed. Close this browser and contact your administrator.";
    } finally { byId("submit").disabled = false; }
  };
  window.addEventListener("pagehide", () => clear(""));
  if (https) {
    byId("submit").disabled = true;
    (async () => {
      if (byId("google")) {
        const step = await verify({op:"google"}).catch(() => null);
        if (step && (await window.ManagerFactors.complete(step,verify)).changed) return clear(window.ManagerFactors.enrolled);
      }
      await refresh();
    })().catch(() => clear("")).finally(() => { byId("submit").disabled = false; });
  }
})();
