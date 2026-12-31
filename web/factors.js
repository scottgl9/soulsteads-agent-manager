"use strict";
// Shared by the owner console and the isolated team page. Keep challenges,
// returned credentials and enrollment material in the current interaction.
window.ManagerFactors = (() => {
  const supported = window.isSecureContext && !!window.PublicKeyCredential?.parseCreationOptionsFromJSON
    && !!window.PublicKeyCredential?.parseRequestOptionsFromJSON && !!window.PublicKeyCredential.prototype.toJSON;
  function node(tag, text) {
    const item = document.createElement(tag);
    if (text) item.textContent = text;
    return item;
  }
  function button(text, click) {
    const item = node("button", text);
    item.type = "button";
    item.onclick = click;
    return item;
  }
  function open(title) {
    const dialog = node("dialog");
    dialog.className = "factor-dialog";
    dialog.setAttribute("aria-label", title);
    dialog.append(node("h2", title));
    document.body.append(dialog);
    const dispose = () => dialog.close();
    const timer = setTimeout(dispose, 120000);
    window.addEventListener("pagehide", dispose, {once:true});
    dialog.onclose = () => {
      clearTimeout(timer);
      window.removeEventListener("pagehide", dispose);
      dialog.replaceChildren();
      dialog.remove();
    };
    return dialog;
  }
  async function passkey(options, register) {
    if (!supported) throw new Error("unsupported");
    const publicKey = register
      ? PublicKeyCredential.parseCreationOptionsFromJSON(options.publicKey)
      : PublicKeyCredential.parseRequestOptionsFromJSON(options.publicKey);
    const result = register ? await navigator.credentials.create({publicKey})
      : await navigator.credentials.get({publicKey});
    return {method:register ? "register" : "passkey", value:result.toJSON()};
  }
  function qr(setup) {
    const size = setup.width, scale = 5;
    const canvas = node("canvas");
    canvas.setAttribute("aria-label", "Scan in your authenticator app");
    canvas.width = canvas.height = (size + 8) * scale;
    const ctx = canvas.getContext("2d");
    ctx.fillStyle = "white";
    ctx.fillRect(0, 0, canvas.width, canvas.height);
    ctx.fillStyle = "black";
    for (let i = 0; i < size * size; i++) {
      if (setup.pixels[i] === "1") ctx.fillRect((4 + i % size) * scale,
        (4 + Math.floor(i / size)) * scale, scale, scale);
    }
    return canvas;
  }
  function promptProof(step) {
    if (!step.totp && !step.secret) return passkey(step.options, false);
    return new Promise((resolve, reject) => {
      const dialog = open(step.secret ? "Set up authenticator" : "Verify sign-in");
      if (step.secret) {
        const manual = node("details");
        manual.append(node("summary","Enter setup key manually"), node("code",step.secret));
        dialog.append(node("p","Scan the QR code with your authenticator app. Keep the setup key private."),qr(step),manual);
      }
      if (!step.secret) dialog.append(node("p","Enter a fresh code. If you just used one, wait for the next code."));
      const form = node("form");
      const label = node("label","Six-digit authenticator code");
      const code = node("input");
      code.inputMode = "numeric";
      code.autocomplete = "one-time-code";
      code.maxLength = 6;
      code.pattern = "[0-9]{6}";
      code.required = true;
      label.append(code);
      const submit = node("button",step.secret ? "Enable authenticator" : "Verify");
      submit.className = "primary";
      form.append(label,submit);
      form.onsubmit = event => {
        event.preventDefault();
        resolve({method:"totp",value:code.value});
        code.value = "";
        dialog.close();
      };
      dialog.append(form);
      if (step.options && supported) dialog.append(button("Use a passkey", () => {
        resolve(passkey(step.options,false));
        dialog.close();
      }));
      dialog.append(button("Cancel", () => dialog.close()));
      dialog.addEventListener("close", () => reject(new Error("cancelled")), {once:true});
      dialog.showModal();
      code.focus();
    });
  }
  async function enroll(step, send) {
    const choice = await new Promise((resolve, reject) => {
      const dialog = open("Verification required");
      function select(action) { resolve(action); dialog.close(); }
      dialog.append(node("p","Your sign-in policy requires a passkey or authenticator. Add a method, then sign in again."),
        button("Set up authenticator", () => select({op:"start_totp"})));
      if (supported && step.webauthn) {
        const form = node("form");
        const label = node("label","Passkey name");
        const name = node("input");
        name.required = true;
        name.maxLength = 64;
        name.placeholder = "Work laptop";
        label.append(name);
        form.append(label,node("button","Add passkey"));
        form.onsubmit = event => {
          event.preventDefault();
          select({op:"start_passkey",label:name.value});
        };
        dialog.append(form);
      }
      dialog.append(button("Cancel", () => dialog.close()));
      dialog.addEventListener("close", () => reject(new Error("cancelled")), {once:true});
      dialog.showModal();
    });
    const setup = action => send({op:"enroll",ticket:step.challenge,action});
    const start = await setup(choice);
    const proof = start.secret ? await promptProof(start) : await passkey(start.options,true);
    return setup({op:"confirm",challenge:start.challenge,proof});
  }
  const enrolled = "Method added. Sign in again. If you just used a code, wait for the next one.";
  async function complete(step, send) {
    if (step.enroll) return enroll(step,send);
    if (!step.challenge) return step;
    return send({op:"finish",challenge:step.challenge,proof:await promptProof(step)});
  }
  function settings(parent, send, changed) {
    const section = node("section");
    section.className = "card factor-settings";
    const heading = node("h2","Sign-in security");
    const body = node("div");
    const status = node("p");
    status.setAttribute("role","status");
    section.append(heading,body,status);
    parent.append(section);
    let busy = false;
    async function run(task) {
      if (busy) return;
      busy = true;
      status.textContent = "";
      for (const control of body.querySelectorAll("button")) control.disabled = true;
      try {
        const result = await task();
        if (result?.changed && section.isConnected) changed("Sign-in methods updated. Sign in again. If you just used a code, wait for the next one.");
      } catch (error) {
        status.textContent = error.message === "409" ? "Sign in again before changing methods. For a new passkey, choose an unused key."
          : error.message === "cancelled" || error.name === "NotAllowedError" ? "Setup cancelled or expired."
          : "Could not save this method. Sign in again and restart setup with a new code or passkey.";
      } finally {
        busy = false;
        for (const control of body.querySelectorAll("button")) control.disabled = false;
      }
    }
    function remove(id, label) {
      if (!confirm("Remove " + label + "? Removing your last method restores the original sign-in requirements. You will be signed out.")) return;
      run(() => send({op:"remove",id}));
    }
    function row(label, control) {
      const line = node("div");
      line.className = "row";
      line.append(node("strong",label),control);
      body.append(line);
    }
    async function load() {
      const methods = await send({op:"status"});
      body.replaceChildren(node("p","Use a passkey or an authenticator app to protect sign-in. Changes require a sign-in within the last five minutes and end all sessions."));
      const last = methods.required && Number(!!methods.totp) + methods.passkeys.length === 1;
      if (methods.required) body.append(node("p","Verification is required. Keep at least one method enrolled."));
      if (methods.totp) row("Authenticator enabled",last ? node("span","Required") : button("Remove authenticator",() => remove(methods.totp,"authenticator")));
      else body.append(button("Set up authenticator",() => run(async () => {
        const step = await send({op:"start_totp"});
        const proof = await promptProof(step);
        return send({op:"confirm",challenge:step.challenge,proof});
      })));
      for (const key of methods.passkeys) row(key.label,last ? node("span","Required") : button("Remove passkey",() => remove(key.id,key.label)));
      if (!methods.webauthn || !supported) {
        body.append(node("p","Passkeys require the Manager HTTPS hostname and a compatible browser."));
      } else if (methods.passkeys.length < 8) {
        const form = node("form");
        const label = node("label","Passkey name");
        const input = node("input");
        input.placeholder = "Work laptop";
        input.required = true;
        input.maxLength = 64;
        label.append(input);
        form.append(label,node("button","Add passkey"));
        form.onsubmit = event => {
          event.preventDefault();
          run(async () => {
            const step = await send({op:"start_passkey",label:input.value});
            const proof = await passkey(step.options,true);
            return send({op:"confirm",challenge:step.challenge,proof});
          });
        };
        body.append(form);
      }
    }
    body.append(button("Manage sign-in methods",() => run(load)));
  }
  return {supported, complete, settings, enrolled};
})();
