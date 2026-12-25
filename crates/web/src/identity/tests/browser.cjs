// Launch an isolated browser. Only trust this test's ephemeral certificate.
const assert = require("node:assert/strict");
const { X509Certificate, createHash } = require("node:crypto");
const { readFileSync } = require("node:fs");
const { chromium } = require("playwright");

async function run() {
  const [port, file] = process.argv.slice(2);
  const app = "https://news.home.test:" + port;
  const dashboard = "https://home.test:" + port;
  const fixture = JSON.parse(readFileSync(0, "utf8"));
  const publicKey = new X509Certificate(readFileSync(file)).publicKey;
  const key = publicKey.export({ type: "spki", format: "der" });
  const pin = createHash("sha256").update(key).digest("base64");
  const browser = await chromium.launch({
    args: [
      "--no-proxy-server",
      "--host-resolver-rules=MAP *.home.test 127.0.0.1,MAP home.test 127.0.0.1",
      "--ignore-certificate-errors-spki-list=" + pin,
    ],
  });
  try {
    const page = await browser.newPage();
    page.setDefaultTimeout(10000);
    await page.goto(app);
    assert.equal(new URL(page.url()).origin, dashboard);
    await page.getByLabel("Name").fill(fixture.user);
    await page.getByLabel("Gateway password").fill(fixture.password);
    const clock = () => Math.floor(Date.now() / 1000);
    if (clock() % 30 === 29) await new Promise(resolve => setTimeout(resolve, 1100));
    const index = Math.floor(clock() / 30) - fixture.step;
    await page.getByLabel("Authenticator code").fill(fixture.codes[index]);
    await page.getByRole("button", { name: "Sign in" }).click();
    await page.getByText("Hello", { exact: true }).waitFor();
    assert.equal(page.url(), app + "/");
    assert.equal(await page.evaluate(() => document.cookie), "mine=works");
    await page.reload();
    await page.getByText("Hello", { exact: true }).waitFor();
    await page.goto(app + "/_trine/auth/logout");
    await page.getByRole("button", { name: "Sign out" }).click();
    await page.getByText("Signed out of Trine access for this app.").waitFor();
    await page.goto(app);
    assert.equal(new URL(page.url()).origin, dashboard);
  } finally {
    await browser.close();
  }
}

run().catch((error) => {
  console.error(error);
  process.exitCode = 1;
});
