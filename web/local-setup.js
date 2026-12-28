"use strict";
const form = document.getElementById("local-setup");
form.addEventListener("submit", async event => {
  event.preventDefault();
  const button = form.querySelector("button");
  const status = document.getElementById("problem");
  const username = document.getElementById("username");
  const password = document.getElementById("password");
  const grant = document.getElementById("grant");
  const name = username.value.trim();
  if (!/^[A-Za-z0-9][A-Za-z0-9._-]{0,47}$/.test(name)) {
    status.textContent = "Check the username format above.";
    username.focus();
    return;
  }
  if (Array.from(password.value).length < 15 || new TextEncoder().encode(password.value).length > 512) {
    status.textContent = "Use at least 15 characters and at most 512 UTF-8 bytes for your password.";
    password.focus();
    return;
  }
  button.disabled = true;
  status.textContent = "Creating your account…";
  try {
    const response = await fetch("/api/owner/setup", {method:"POST", cache:"no-store", redirect:"error", credentials:"omit", headers:{"Content-Type":"application/json", Authorization:`Bearer ${grant.value}`}, body:JSON.stringify({username:name, password:password.value})});
    if (!response.ok) {
      if (response.status === 401 || response.status === 403 || response.status === 409) {
        password.value = "";
        status.textContent = response.status === 409 ? "An owner account already exists. " : "This setup session has expired. Return to Manager and use a one-time enrollment code from the host. ";
        const link = document.createElement("a"); link.href = "/"; link.textContent = "Return to Manager"; status.append(link);
      } else {
        status.textContent = response.status === 400 ? "Check the username and password requirements above." : "Could not create the account. Check the Manager service and try again.";
      }
      button.disabled = false;
      return;
    }
    password.value = "";
    grant.value = "";
    form.replaceChildren();
    const heading = document.createElement("h1"); heading.textContent = "Account created";
    const text = document.createElement("p"); text.textContent = "Sign in with your username and password.";
    const link = document.createElement("a"); link.href = "/"; link.textContent = "Sign in";
    form.append(heading, text, link);
  } catch {
    status.textContent = "Could not contact Manager. Check the service and try again.";
    button.disabled = false;
  }
});
