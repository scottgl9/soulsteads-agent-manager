"use strict";
const form = document.getElementById("local-setup");
form.addEventListener("submit", async event => {
  event.preventDefault();
  const button = form.querySelector("button");
  const status = document.getElementById("problem");
  const password = document.getElementById("password");
  const grant = document.getElementById("grant");
  button.disabled = true;
  try {
    const response = await fetch("/api/owner/setup", {method:"POST", cache:"no-store", redirect:"error", credentials:"omit", headers:{"Content-Type":"application/json", Authorization:`Bearer ${grant.value}`}, body:JSON.stringify({username:document.getElementById("username").value.trim(), password:password.value})});
    password.value = "";
    if (!response.ok) throw new Error(String(response.status));
    grant.value = "";
    form.replaceChildren();
    const heading = document.createElement("h1"); heading.textContent = "Account created";
    const text = document.createElement("p"); text.textContent = "Sign in with your username and password.";
    const link = document.createElement("a"); link.href = "/"; link.textContent = "Sign in";
    form.append(heading, text, link);
  } catch {
    status.textContent = "Account setup did not complete. Check the username and password, or open the private setup launcher again.";
    button.disabled = false;
  }
});
