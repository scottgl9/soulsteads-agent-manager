const assert = require("node:assert/strict");
const {createHmac} = require("node:crypto");
const {setTimeout:pause} = require("node:timers/promises");

// Independent RFC 6238 calculation from the manually entered setup key.
function code(key, offset = 0) {
  const bits = [...key].map(c => "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567".indexOf(c)
    .toString(2).padStart(5,"0")).join("");
  const raw = Buffer.from(bits.match(/.{8}/g).map(b => parseInt(b,2)));
  const step = Buffer.alloc(8);
  step.writeBigUInt64BE(BigInt(Math.floor(Date.now()/30000) + offset));
  const mac = createHmac("sha1",raw).update(step).digest();
  return String((mac.readUInt32BE(mac[19] & 15) & 0x7fffffff) % 1000000).padStart(6,"0");
}

async function enrollAuthenticator(page) {
  await page.getByRole("button",{name:"Set up authenticator",exact:true}).click();
  const key = await page.locator("dialog details code").textContent();
  assert(/^[A-Z2-7]{32}$/.test(key));
  assert(await page.locator("dialog canvas").isVisible());
  // Leave time to submit the previous step, then use a fresh code.
  if (Date.now()%30000>27000) await pause(3100);
  const previous = code(key,-1);
  await page.getByLabel("Six-digit authenticator code").fill(previous);
  await page.getByRole("button",{name:"Enable authenticator"}).click();
  await page.getByLabel("Username",{exact:true}).waitFor();
  return {key,previous};
}
module.exports = {code,enrollAuthenticator};
