// Run only through the disposable loopback namespace in ssh_fleet.py.
const fs = require("node:fs");
const assert = require("node:assert/strict");
const {chromium} = require("playwright");

async function check() {
  const [url, state] = process.argv.slice(2);
  const browser = await chromium.launch({executablePath:process.env.CHROMIUM, chromiumSandbox:true});
  try {
    const page = await browser.newPage();
    page.setDefaultTimeout(10000);
    await page.goto(url);
    await page.getByLabel("Access key").fill(fs.readFileSync("key","utf8").trim());
    const click = name => page.getByRole("button",{name,exact:true}).click();
    await click("Sign in");
    await click("Dashboard");
    const topology = page.getByRole("region",{name:"Network topology"});
    await topology.getByText("fixture-local / local-marker").waitFor();
    if (state === "online") {
      await topology.getByText("fixture-remote / notes").waitFor();
      await page.getByLabel("Dashboard scope").selectOption("agent:atlas");
      await page.getByText("Remote session through SSH inventory").waitFor();
      assert.equal(await topology.getByText("fixture-local / local-marker").count(),0);
    } else {
      await topology.getByText("Current links unknown").waitFor();
      assert.equal(await page.getByText("Remote session through SSH inventory").count(),0);
    }
  } finally {
    await browser.close();
  }
}

check().catch(e => { console.error(e.name, "dashboard check failed", process.argv[3]); process.exitCode = 1; });
