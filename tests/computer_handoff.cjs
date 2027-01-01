// Run only against the disposable viewer created by test_widget_products.py.
const assert = require("node:assert/strict");
const fs = require("node:fs");
const playwright = require("playwright");

async function check(url, keyFile) {
  assert.match(url, /^http:\/\/127\.0\.0\.1:\d+\/$/);
  const browser = await playwright.chromium.launch({
    executablePath: process.env.CHROMIUM, chromiumSandbox: true
  });
  try {
    const page = await browser.newPage();
    page.setDefaultTimeout(8000);
    const connect = async () => {
      await page.getByLabel("Viewer access key").fill(fs.readFileSync(keyFile, "utf8").trim());
      await page.getByRole("button", {name: "Connect", exact: true}).click();
    };
    const take = () => page.getByRole("button", {name: "Take control"}).click();
    const release = page.getByRole("button", {name: "Return to agent"});
    await page.goto(url);
    await connect();
    await page.getByText("Watching", {exact: true}).waitFor();
    await take();
    await page.getByText("You’re in control", {exact: true}).waitFor();
    await page.reload();
    assert.equal(await page.getByLabel("Viewer access key").inputValue(), "");
    await connect();
    await page.getByText("Agent paused", {exact: true}).waitFor();
    assert.equal(await release.isDisabled(), true);
    await take();
    await release.click();
    await page.getByText("Watching", {exact: true}).waitFor();
  } finally {
    await browser.close();
  }
}

check(...process.argv.slice(2)).catch(error => {
  console.error(error);
  process.exitCode = 1;
});
