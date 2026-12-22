// Checks the built console against the stand-in Pi. `actions` clicks through everything it can do,
// `layouts` opens every screen at several sizes. Add a folder to keep screenshots.
import assert from "node:assert/strict";
import { existsSync } from "node:fs";
import { chromium } from "playwright";
import { KEY, ORIGIN as origin, serve } from "./fake-pi.mjs";

const [part, shots] = process.argv.slice(2);
const server = await serve();
const browser = await chromium.launch(existsSync(chromium.executablePath()) ? {} : { executablePath: "/opt/pw-browsers/chromium" });
const context = await browser.newContext({ viewport: { width: 1440, height: 950 } });
const page = await context.newPage();
page.setDefaultTimeout(6000);
const errors = [];
const watch = (p) => {
  p.on("pageerror", (e) => errors.push(e.message));
  p.on("console", (m) => m.type() === "error" && !/Failed to load resource/.test(m.text()) && errors.push(m.text()));
  p.on("request", (r) => !r.url().startsWith(origin) && errors.push("External request " + r.url()));
};
watch(page);
const fake = (body) => fetch(origin + "/fake", { method: "POST", body: JSON.stringify({ speed: 150, ...body }) });
const button = (name, scope = page) => scope.getByRole("button", { name, exact: true });
const dialog = page.getByRole("dialog");
const go = async (hash) => {
  await page.goto(origin + "/#/" + hash);
  await page.locator("main h1").first().waitFor();
};
const token = () => page.evaluate(() => localStorage.getItem("trine-session"));
const read = async (path) => (await page.request.get(origin + "/api/" + path, { headers: { "X-Trine-Session": await token() } })).json();
const vm = async (id) => (await read("state")).vms.find((v) => v.id === id);
/** Confirms the open dialog, waits for the job and returns the new state. */
const confirm = async (word) => {
  await button(word, dialog).click();
  await dialog.waitFor({ state: "hidden" });
  return settle();
};
const settle = async () => {
  await page.waitForTimeout(100);
  while ((await read("state")).working) await page.waitForTimeout(100);
  await page.locator(".banner.busy").waitFor({ state: "hidden", timeout: 9000 });
  return read("state");
};
const step = async (name, fn) => {
  try {
    await fn();
    console.log("ok   " + name);
  } catch (e) {
    if (shots) await page.screenshot({ path: shots + "/failed.png" });
    console.log("FAIL " + name);
    throw e;
  }
};

try {
  await fake({ scenario: "well" });
  if (part === "actions") await actions();
  else await layouts();
  assert.deepEqual(errors, []);
  console.log("All " + part + " passed.");
} finally {
  await browser.close();
  server.closeAllConnections();
  server.close();
}

async function actions() {
  await step("sign in, refuse a wrong key, keep the session", async () => {
    await page.goto(origin);
    await page.getByLabel("Administrator key").fill("wrong");
    await button("Sign in").click();
    await page.getByRole("alert").getByText("Invalid key").waitFor();
    await page.getByLabel("Administrator key").fill(KEY);
    await button("Sign in").click();
    await page.getByRole("heading", { name: "Apps", exact: true }).waitFor();
    await page.reload();
    await page.getByRole("heading", { name: "Apps", exact: true }).waitFor();
  });
  await step("open apps from the list", async () => {
    const popup = context.waitForEvent("page");
    await page.getByRole("link", { name: "Open Preview in a new tab" }).click();
    const site = await popup;
    await site.getByRole("heading", { name: "Hello from the fake Pi" }).waitFor();
    await site.close();
    assert.equal(await page.getByRole("link", { name: "Open OpenCode in a new tab" }).getAttribute("href"), "http://127.0.0.1:14096/");
    assert.equal(await page.getByRole("link", { name: "Open Miniflux in a new tab" }).getAttribute("href"), "http://127.0.0.1:18086/");
    assert.equal(await page.getByRole("link", { name: "Open Git in a new tab" }).getAttribute("href"), "http://localhost:4181/");
  });
  await step("stop, filter, start and restart", async () => {
    await button("Stop Miniflux").click();
    await confirm("Stop");
    assert.equal((await vm(5)).pid, null);
    await button("Stopped").click();
    assert.equal(await page.locator("tbody tr").count(), 1);
    await button("Start Miniflux").click();
    await page.getByText("No apps match this filter.").waitFor();
    await button("All").click();
    const { pid } = await vm(5);
    await button("Restart Miniflux").click();
    await confirm("Restart");
    assert.notEqual((await vm(5)).pid, pid);
  });
  await step("icons view is remembered", async () => {
    await button("Show as icons").click();
    await page.reload();
    await button("Show as table").click();
  });
  await step("add a blank microVM, refuse its name twice", async () => {
    await button("Add blank microVM").click();
    await page.getByLabel("Name", { exact: true }).fill("Scratch");
    await confirm("Add it");
    assert.equal((await vm(7)).policy, null);
    await button("Add blank microVM").click();
    await page.getByLabel("Name", { exact: true }).fill("Scratch");
    await button("Add it", dialog).click();
    await dialog.getByText("Use a unique name").waitFor();
    await page.keyboard.press("Escape");
    await go("apps/7");
    assert.equal(await page.locator(".tabs a").count(), 2);
    await button("Start Scratch").click();
    await page.locator(".hero").getByText("Healthy").waitFor();
  });
  await step("store: install a site", async () => {
    await go("store");
    assert.equal(await button("Get Zola").count(), 2);
    await page.locator(".shelf").getByText("Feed reader").click();
    await page.getByText("Apache-2.0").waitFor();
    await go("store/zola");
    await button("Get Zola").click();
    await page.getByLabel("Name", { exact: true }).fill("Garden");
    await page.getByLabel("Nightly copies").uncheck();
    assert(await page.getByLabel("Start at boot").isDisabled());
    await dialog.getByText("Only 64 MiB of the boot budget is left").waitFor();
    const s = await confirm("Install");
    const made = s.vms.find((v) => v.name === "Garden");
    assert(made.healthy && !made.policy.backup && !made.policy.autostart);
    await page.locator("tbody").getByText("Garden").waitFor();
  });
  await step("clone, remove and reattach", async () => {
    await go("apps/8");
    await button("Clone this site").click();
    await page.getByLabel("Name", { exact: true }).fill("Garden two");
    await confirm("Clone");
    await go("apps/9");
    await button("Remove, keep the disk").click();
    await confirm("Remove");
    assert((await vm(9)).policy.archived);
    await button("Reattach Garden two").click();
    await confirm("Reattach");
    assert(!(await vm(9)).policy.archived);
    await go("apps/1");
    assert.equal(await button("Remove, keep the disk").count(), 0);
  });
  await step("update and roll back", async () => {
    await go("apps");
    await button("Update Git").click();
    await confirm("Update");
    assert.equal((await vm(3)).policy.version, "17.0.5+trine.1");
    await go("apps/3/versions");
    await button("Roll back").click();
    await confirm("Roll back");
    assert.equal((await vm(3)).policy.version, "17.0.4+trine.3");
  });
  await step("change settings within the boot budget", async () => {
    await go("apps/5/settings");
    const cap = page.getByLabel("Memory cap in MiB");
    await cap.fill("400");
    await page.getByText("Choose between 448 and 1536 MiB.").waitFor();
    await cap.fill("1500");
    await page.getByText("over the boot budget").waitFor();
    assert(await button("Save settings").isDisabled());
    await cap.fill("480");
    await page.getByLabel("High").check();
    await page.getByLabel("Restart after a crash").uncheck();
    await button("Save settings").click();
    await settle();
    const { policy } = await vm(5);
    assert.deepEqual([policy.limit_mib, policy.weight, policy.restart, policy.backup], [480, 400, false, true]);
    assert(await button("Save settings").isDisabled());
  });
  await step("environment variables, one by one and pasted", async () => {
    await go("apps/6/environment");
    await page.getByText("ANTHROPIC_API_KEY", { exact: true }).waitFor();
    await page.getByLabel("Name", { exact: true }).fill("OPENCODE_PASSWORD");
    await page.getByLabel("Value", { exact: true }).fill("x");
    await button("Save and restart").click();
    await page.getByRole("alert").getByText("reserved name").waitFor();
    await button("Paste .env").click();
    await page.locator("textarea").fill("# note\nONE=1\nONE=2");
    await button("Save and restart").click();
    await page.getByText("Duplicate name on line 3.").waitFor();
    await page.locator("textarea").fill("# note\nONE='a b'\nTWO=x=y$");
    await button("Save and restart").click();
    await button("Remove TWO").click();
    await button("Save and restart").click();
    await page.getByText("TWO", { exact: true }).waitFor({ state: "hidden" });
    assert.deepEqual((await read("vms/6/environment")).names, ["ANTHROPIC_BASE_URL", "ONE"]);
  });
  await step("config files and commands", async () => {
    await go("apps/6/files");
    const text = page.getByLabel("File contents", { exact: true });
    await text.fill("{");
    await button("Save and restart").click();
    await page.getByRole("alert").getByText("Check the JSON").waitFor();
    await button("Discard edits").click();
    await button("Use example").click();
    await button("Save and restart").click();
    await button("Remove file").waitFor();
    await button("New command").click();
    await text.fill("Check the tests for $ARGUMENTS.");
    await page.getByLabel("Command name").fill("review");
    await button("Save and restart").click();
    await page.getByText("built into OpenCode").waitFor();
    await page.getByLabel("Command name").fill("check-tests");
    await button("Save and restart").click();
    await settle();
    assert.equal((await read("settings")).files["commands/check-tests.md"], "Check the tests for $ARGUMENTS.");
    await button("Remove file").click();
    await confirm("Remove");
    assert.deepEqual(Object.keys((await read("settings")).files), ["opencode.json"]);
  });
  await step("back up, restore and undo", async () => {
    await go("backups");
    await button("Back up now").click();
    await button("Start backup", dialog).click();
    await page.getByText("Backup finished and verified.").waitFor({ timeout: 12000 });
    assert.equal((await read("state")).snapshots.length, 4);
    await page.getByRole("button", { name: /^Restore Git from/ }).first().click();
    await confirm("Restore");
    await go("apps/3/copies");
    assert.equal(await page.getByRole("button", { name: /^Restore / }).count(), 4);
    await button("Undo the restore").click();
    await confirm("Undo restore");
    assert.equal((await vm(3)).undo, false);
    await go("apps/5");
    await button("Stop Miniflux").click();
    await confirm("Stop");
    await go("apps/5/copies");
    await page.getByRole("button", { name: /^Restore / }).first().click();
    await confirm("Restore");
    assert.equal((await vm(5)).state, "inactive");
  });
  await step("mail connection locks both ends", async () => {
    await go("access");
    await button("Test connection").click();
    await confirm("Test");
    await button("Allow mail").click();
    await confirm("Allow mail");
    await button("Rotate credential").click();
    const s = await confirm("Rotate");
    assert.equal(s.network.generation, 2);
    await go("apps/3/versions");
    assert(await button("Update").isDisabled());
    await go("access");
    await button("Revoke access").click();
    await confirm("Revoke");
    await button("Allow mail").waitFor();
  });
  await step("shared secrets", async () => {
    await button("New secret").click();
    await page.getByLabel("Secret name").fill("test-key");
    await page.getByLabel("Secret value").fill("hidden-value");
    await confirm("Create");
    await button("Grant test-key").click();
    await page.getByRole("combobox", { name: "App" }).selectOption("5");
    await page.getByLabel("Environment variable").fill("TEST_KEY");
    await dialog.getByText("Applies when you next start Miniflux.").waitFor();
    await confirm("Grant");
    await button("Rotate test-key").click();
    await page.getByLabel("Secret value").fill("hidden-again");
    await confirm("Rotate");
    await button("Revoke test-key from Miniflux").click();
    await confirm("Revoke");
    await button("Delete test-key").click();
    await confirm("Delete");
    assert.equal((await read("settings")).secrets.length, 1);
    assert(!(await page.content()).includes("hidden-"));
  });
  await step("mailbox: read, send, close", async () => {
    await go("apps/4");
    await button("Open Local mail").click();
    await page.getByLabel("Mailbox password").fill("nope");
    await button("Open inbox").click();
    await page.getByText("Mailbox sign-in failed").waitFor();
    await page.getByLabel("Mailbox password").fill("mail");
    await button("Open inbox").click();
    await page.getByText("This message is shortened.").waitFor();
    await button("Compose").click();
    await page.getByLabel("Subject").fill("Hello");
    await page.getByLabel("Message", { exact: true }).fill("From the test");
    await button("Send locally").click();
    await page.locator("article").getByText("From the test").waitFor();
    await button("Close mailbox").click();
    await page.getByLabel("Mailbox password").waitFor();
  });
  await step("logs, box and activity", async () => {
    await go("apps/4/logs");
    await page.getByText("health check passed").waitFor();
    await button("Refresh").click();
    await go("box");
    assert.equal(await page.locator(".chart").count(), 4);
    await page.locator(".area").last().hover();
    await page.locator(".hot").waitFor();
    await go("activity");
    await page.locator(".event").getByText("can no longer send mail").waitFor();
  });
  await step("changes wait while a job runs", async () => {
    await fake({ speed: 4000 });
    await go("apps");
    await button("Update Git").click();
    await button("Update", dialog).click();
    await page.getByText("Other changes wait until it finishes.").waitFor();
    assert(await button("Stop OpenCode").isDisabled());
    await settle();
  });
  await step("losing the Pi keeps the page and says so", async () => {
    await fake({ down: true });
    await page.getByText("Readings paused.").waitFor({ timeout: 9000 });
    await page.mouse.wheel(0, 600);
    await page.waitForTimeout(200);
    assert((await page.locator(".banner").boundingBox()).y >= 0);
    assert(await button("Stop OpenCode").isDisabled());
    if (shots) await page.screenshot({ path: shots + "/lost.png" });
    await fake({ down: false });
    await button("Reconnect").click();
    await page.getByText("Readings paused.").waitFor({ state: "hidden" });
  });
  await step("a backup says which app it left out", async () => {
    await fake({ scenario: "trouble" });
    await page.reload();
    await go("backups");
    await button("Back up now").click();
    await button("Start backup", dialog).click();
    await page.getByText(/^The last copy finished .* without Miniflux\./).waitFor({ timeout: 12000 });
    if (shots) await page.screenshot({ path: shots + "/left-out.png" });
    await go("apps");
    await page.getByText("The last backup left out Miniflux.").waitFor();
    await go("activity");
    await page.locator(".event").getByText("was left out of the backup").waitFor();
    await fake({ scenario: "well" });
    await page.reload();
    await page.getByRole("heading", { name: "Activity", exact: true }).waitFor();
  });
  await step("sign in with a ticket, sign out", async () => {
    await button("Whitefield, Live").click();
    await button("Sign out").click();
    await page.getByLabel("Administrator key").waitFor();
    assert.equal(await token(), null);
    const reply = await page.request.post(origin + "/api/ticket", { headers: { Origin: origin, "X-Trine": "1" }, data: { key: KEY } });
    const { ticket } = await reply.json();
    await page.goto("about:blank");
    await page.goto(origin + "/#" + ticket);
    await page.getByRole("heading", { name: "Apps", exact: true }).waitFor();
    assert.equal(page.url(), origin + "/");
  });
}

async function layouts() {
  await page.goto(origin);
  await page.getByLabel("Administrator key").fill(KEY);
  await button("Sign in").click();
  await page.getByRole("heading", { name: "Apps", exact: true }).waitFor();
  const screens = ["apps", "store", "store/zola", "backups", "access", "box", "activity", "apps/1", "apps/3/copies", "apps/3/versions", "apps/4/mailbox", "apps/5", "apps/5/settings", "apps/6/environment", "apps/6/files", "apps/6/logs", "apps/7"];
  await fake({ scenario: "trouble" });
  const storageState = await context.storageState();
  const sizes = [[1440, 950, "light"], [1280, 860, "dark"], [1024, 800, "light"], [870, 800, "light"], [390, 844, "light"], [390, 844, "dark"]];
  await Promise.all(sizes.map(([width, height, colorScheme]) =>
    step("no overflow at " + width + ", " + colorScheme, async () => {
      const other = await browser.newContext({ viewport: { width, height }, colorScheme, storageState });
      const p = await other.newPage();
      watch(p);
      for (const s of screens) {
        await p.goto(origin + "/#/" + s);
        await p.locator("main h1").first().waitFor();
        await p.waitForTimeout(120);
        const wide = await p.evaluate(() => document.documentElement.scrollWidth - innerWidth);
        if (shots) await p.screenshot({ path: shots + "/" + [width, colorScheme, s.replaceAll("/", "-")].join("_") + ".png", fullPage: true });
        assert(wide <= 0, s + " is " + wide + "px too wide");
      }
      await other.close();
    }),
  ));
  await fake({ scenario: "empty" });
  await step("empty box", async () => {
    for (const s of ["backups", "access", "activity", "apps/3/copies", "box"]) await go(s);
  });
}
