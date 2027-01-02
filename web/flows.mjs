// Goes through the dashboard as an owner would, against `trine dev --demo`.
//   cargo build && cd web && pnpm test
// `node flows.mjs FOLDER` also saves a picture of every page there.
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { copyFileSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { request } from "node:http";
import { createHmac } from "node:crypto";
import { createRequire } from "node:module";
import { connect } from "node:net";
import { tmpdir, userInfo } from "node:os";
import { dirname, join } from "node:path";

const require = createRequire(import.meta.url);
const { chromium } = require("playwright");
const axe = readFileSync(require.resolve("axe-core/axe.min.js"), "utf8");
const pictures = process.argv[2];
if (pictures) mkdirSync(pictures, { recursive: true });

const PORT = 7499;
const box = `http://localhost:${PORT}`;
const folder = mkdtempSync(join(tmpdir(), "trine-flows-"));
mkdirSync(join(folder, "apps"));
writeFileSync(
  join(folder, "apps/linkding.toml"),
  `name = "linkding"
title = "Linkding"
about = "Bookmarks that you can find again."
memory = "256M"
disk = "1G"
web = { port = 9090, needs_https = "always" }

[services.linkding]
image = "docker.io/sissbruecker/linkding:1.44.1"
data = ["/etc/linkding/data"]
`,
);
writeFileSync(
  join(folder, "apps/listmonk.toml"),
  `name = "listmonk"
title = "Listmonk"
about = "Sends newsletters."
memory = "128M"
disk = "1G"
web = { port = 9000 }

[secrets.mail_password]
about = "The password of your mail account."

[services.listmonk]
image = "docker.io/listmonk/listmonk:v5.1.0"
env = { MAIL_PASSWORD = "{{secret.mail_password}}" }
`,
);
for (const shipped of ["pocket-id.toml", "uptime-kuma.toml"]) copyFileSync(join(import.meta.dirname, "../apps", shipped), join(folder, "apps", shipped));
// Trine finds the catalog in the folder it is started from.
// Pairing would call a relay on the internet. Nothing answers at this address.
const relay = ["--relay", "http://localhost:9"];
const binary = join(import.meta.dirname, "../target/debug/trine");
const trine = spawn(binary, ["dev", "--demo", "--port", String(PORT), "--pages", join(import.meta.dirname, "dist"), ...relay], {
  cwd: folder,
  stdio: ["ignore", "pipe", "inherit"],
});
const said = await new Promise((ready, fail) => {
  let text = "";
  trine.stdout.on("data", (part) => {
    text += part;
    if (text.includes("The demo is ready.")) ready(text);
  });
  trine.on("exit", () => fail(Error("trine dev ended: " + text)));
});
const password = /Password +(\S+)/.exec(said)[1];
const socket = /TRINE_SOCKET=(\S+)/.exec(said)[1];
const agentToken = /TRINE_TOKEN=(\S+)/.exec(said)[1];

const browser = await chromium.launch();
const context = await browser.newContext({ viewport: { width: 1280, height: 860 } });
const page = await context.newPage();
page.setDefaultTimeout(8000);
const errors = [];
const operations = new Map();
const watch = (p) => {
  p.on("pageerror", (e) => errors.push(e.message));
  p.on("console", (m) => m.type() === "error" && !/Failed to load resource/.test(m.text()) && errors.push(m.text()));
  p.on("request", (r) => {
    if (new URL(r.url()).host !== `localhost:${PORT}`) errors.push("A request to " + r.url());
    if (r.url() !== box + "/api" || r.method() !== "POST") return;
    const { op, ...fields } = r.postDataJSON();
    // Browser sessions and refresh are private. Keep only operation and field names.
    if (["set_up", "sign_in", "sign_out", "news", "owner_factor"].includes(op)) return;
    const name = fields.action?.do ?? op;
    if (!operations.has(name)) operations.set(name, new Set());
    for (const key of Object.keys(fields.action ?? fields)) {
      if (key === "do" || (op === "approve" && ["secrets", "owner_code"].includes(key))) continue;
      operations.get(name).add(key === "confirm_text" ? "words" : key);
    }
    if (op === "propose") operations.get(name).add("why");
  });
};
watch(page);

const button = (name, scope = page) => scope.getByRole("button", { name, exact: true });
const dialog = page.getByRole("dialog");
const heading = (name) => page.getByRole("heading", { level: 1, name }).waitFor();
const open = async (path) => {
  await page.goto(box + path);
  await page.locator("main h1").waitFor();
};
const saved = () => page.evaluate(() => localStorage.getItem("trine-session"));
const send = async (token, body) => {
  const reply = await fetch(box + "/api", { method: "POST", headers: { Authorization: "Bearer " + token }, body: JSON.stringify(body) });
  return { status: reply.status, ...(await reply.json()) };
};
const asAgent = (body) => send(agentToken, body);
/** On the engine's own socket, as the programs of this computer's user do. */
const direct = (request, token = "") =>
  new Promise((answer, fail) => {
    const line = connect(socket, () => line.write(JSON.stringify({ token, agent: "claude", request }) + "\n"));
    let text = "";
    line
      .on("data", (part) => {
        text += part;
        // The engine keeps the connection open for more.
        if (text.endsWith("\n")) line.end(() => answer(JSON.parse(text)));
      })
      .on("error", fail);
  });
const app = async (name) => (await asAgent({ op: "status" })).apps.find((a) => a.name === name);
/** Sends the form for an invitation, and reads the link that only the owner sees. */
const linkFor = async (person) => {
  await button("Get the link").click();
  const shown = page.getByRole("region", { name: "Only shown now" });
  const link = await shown.locator(".command pre").textContent();
  assert.match(link, new RegExp(`^http://pocket-id\\.localhost:${PORT}/lc/\\S+$`));
  await shown.getByText("trine address NAME.duckdns.org").waitFor();
  if (pictures) await page.screenshot({ path: join(pictures, `invited-${person}.png`), fullPage: true });
  await button("Done").click();
  assert(!(await page.content()).includes(link));
  assert(!JSON.stringify(await asAgent({ op: "changes" })).includes(link));
  return link;
};
/** Until the app is as expected. */
const until = async (name, test) => {
  for (let i = 0; i < 100; i++) {
    if (test(await app(name))) return;
    await new Promise((r) => setTimeout(r, 150));
  }
  assert.fail(name + " is " + JSON.stringify(await app(name)));
};
// What the page says when a change is over. That can take a while when the computer is busy.
const over = (text) => page.getByRole("status").getByText(text).waitFor({ timeout: 25000 });
const well = (a) => a.health === "healthy" && a.change === null;
const signIn = async () => {
  await page.getByLabel("Password").fill(password);
  await button("Sign in").click();
};
const step = async (name, run) => {
  const begin = Date.now();
  try {
    await run();
    console.log("ok   " + name + " (" + ((Date.now() - begin) / 1000).toFixed(1) + " s)");
  } catch (e) {
    console.log("FAIL " + name);
    if (pictures) await page.screenshot({ path: join(pictures, "failed.png") }).catch(() => {});
    throw e;
  }
};

try {
  // On a server of its own, so it needn't wait for the rest.
  const other = woken();
  other.catch(() => {});
  await flows();
  await borders();
  await layouts();
  await other;
  await step("dashboard operations have commands", async () => {
    assert(operations.has("status") && operations.has("apply"));
    for (const [name, fields] of operations) {
      const help = execFileSync(binary, [name, "--help"], { encoding: "utf8" });
      for (const field of fields) {
        const word = new RegExp(`(--${field.replaceAll("_", "-")}|\\b${field.toUpperCase()})\\b`);
        assert.match(help, word, `Missing option for ${name}.${field}`);
      }
    }
  });
  assert.deepEqual(errors, []);
  console.log("All passed.");
} finally {
  await browser.close();
  trine.removeAllListeners("exit");
  trine.kill();
  rmSync(folder, { recursive: true });
}

/** A second box, where a pretend agent is woken for the app that stays down. */
async function woken() {
  await step("a woken agent's run is on the home page and in the activity", async () => {
    const port = PORT - 1;
    const other = spawn(binary, ["dev", "--demo", "--wake", "--port", String(port), "--pages", join(import.meta.dirname, "dist")], {
      cwd: folder,
      stdio: ["ignore", "pipe", "inherit"],
    });
    try {
      await new Promise((ready) => other.stdout.on("data", (part) => String(part).includes("The demo is ready.") && ready()));
      const sizes = await Promise.all([390, 1280].map((width) => browser.newContext({ viewport: { width, height: 844 }, reducedMotion: "reduce" })));
      for (const own of sizes) {
        const p = await own.newPage();
        p.on("pageerror", (e) => errors.push(e.message));
        await p.goto(`http://localhost:${port}`);
        await p.getByLabel("Password").fill(password);
        await button("Sign in", p).click();
        await p.getByText("mealie ran out of memory. I proposed").waitFor({ timeout: 30000 });
        for (const [name, path] of [
          ["woken-home", "/"],
          ["woken-activity", "/activity"],
        ]) {
          await p.goto(`http://localhost:${port}${path}`);
          await p.getByText("Your agent’s words, not Trine’s:").waitFor();
          assert.equal(await p.evaluate(() => document.documentElement.scrollWidth - innerWidth), 0);
          await p.evaluate(axe);
          const { violations } = await p.evaluate(() =>
            axe.run(document, { runOnly: ["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa", "best-practice"] }),
          );
          assert.deepEqual(
            violations.map((v) => v.id),
            [],
          );
          if (pictures) await p.screenshot({ path: join(pictures, `${name}-${p.viewportSize().width}.png`), fullPage: true });
        }
        await own.close();
      }
    } finally {
      other.kill();
    }
  });
}

async function flows() {
  await step("signing in refuses a wrong password and lasts", async () => {
    await page.goto(box);
    const field = page.getByLabel("Password");
    await field.fill("wrong");
    // With the keyboard, what was typed can be seen. That sends nothing, and sending hides it again.
    await page.keyboard.press("Tab");
    await page.keyboard.press("Enter");
    await button("Hide Password").waitFor();
    assert.equal(await field.getAttribute("type"), "text");
    const size = await button("Hide Password").boundingBox();
    assert(size.width >= 44 && size.height >= 44, JSON.stringify(size));
    assert.equal(await page.getByRole("alert").count(), 0);
    if (pictures) await page.screenshot({ path: join(pictures, "password-shown.png") });
    await button("Sign in").click();
    await page.getByRole("alert").getByText("That isn't the password").waitFor();
    await button("Show Password").waitFor();
    assert.equal(await field.getAttribute("type"), "password");
    // A phone's keyboard adds a space after a word.
    await field.fill(password + " ");
    await button("Sign in").click();
    await heading(/One thing needs a look\. One change is waiting/);
    await page.reload();
    await heading(/One thing needs a look/);
  });
  if (pictures) await photograph();

  await step("the owner keeps the backup password, and backs up", async () => {
    await open("/");
    const card = page.getByRole("region", { name: "Keep your backup password" });
    await button("Reveal the backup password", card).click();
    const password = await card.locator("code.shown").textContent();
    assert.match(password, /^([a-z2-9]{4}-){5}[a-z2-9]{4}$/);
    assert(!JSON.stringify(await asAgent({ op: "changes" })).includes(password));
    await page.setViewportSize({ width: 390, height: 844 });
    assert.equal(await page.evaluate(() => document.documentElement.scrollWidth - innerWidth), 0);
    await page.evaluate(axe);
    const { violations } = await page.evaluate(() => axe.run(document));
    assert.deepEqual(
      violations.map((v) => v.id),
      [],
    );
    await page.setViewportSize({ width: 1280, height: 860 });
    await button("I’ve kept it elsewhere").click();
    await button("Yes, I have it", dialog).click();
    await card.waitFor({ state: "hidden" });
    await page.getByText(/^Last backup/).waitFor();
    await page.getByRole("link", { name: "See backups" }).click();
    await heading("Backups");
    await page.getByRole("link", { name: /Immich Copied (just now|today)/ }).waitFor();
    await button("Back up now").click();
    await page.getByRole("heading", { name: "Backing up every app" }).waitFor();
    await page.getByRole("status").getByText("Backed up every app.").waitFor({ timeout: 90000 });
    await button("Reveal the backup password").click();
    await page.getByText(password).waitFor();
    await open("/apps/miniflux/copies");
    await page
      .getByText(/In your backup, version/)
      .first()
      .waitFor();
    await open("/");
  });

  // Where the made-up server keeps the files of its shared folders.
  const film = join(dirname(socket), "../state/folders/films/data/files/Holidays/2024.mkv");
  await step("an app gets a shared folder and a device at home", async () => {
    const file = `name = "frames"
title = "Frames"
about = "Plays your films."
memory = "128M"
disk = "1G"
web = { port = 9000 }
folders = { films = { size = "20G", write = true } }
home = { reach = ["192.168.1.20:80"], answer = ["7359:7359/udp"] }

[services.frames]
image = "docker.io/library/nginx:1.29.1"
folders = { "/films" = "films" }
`;
    const { id } = await asAgent({ op: "propose", action: { do: "apply", file }, reason: "You asked for a place for your films." });
    await open("/changes/" + id);
    for (const effect of [/change and delete what is in the shared folder films/, /192\.168\.1\.20 at home, on port 80/, /can reach it on port 7359 \(UDP\)/])
      await page.getByText(effect).first().waitFor();
    if (pictures) await page.screenshot({ path: join(pictures, "shares.png"), fullPage: true });
    await button("Approve").click();
    while ((await asAgent({ op: "change", id })).state !== "done") await page.waitForTimeout(200);
    await open("/apps/frames");
    await page.getByText("films, which it may change").waitFor();
    await page.getByText("192.168.1.20:80 at home").waitFor();
    await page.getByText(/^(At [\d.]+,|On) port 7359 \(UDP\)/).waitFor();
    mkdirSync(dirname(film));
    writeFileSync(film, "a film");
  });
  await step("backups get another place, which can be undone", async () => {
    const goes = (place) => page.getByRole("strong").filter({ hasText: place }).waitFor({ timeout: 25000 });
    await open("/backups");
    await goes("Seagate Expansion");
    await button("Change the place").click();
    assert(await button("Go on", dialog).isDisabled());
    await dialog.getByLabel(/Somewhere else/).check();
    await dialog.getByLabel("Its address").fill("s3:https://s3.example.org/trine");
    await button("Go on", dialog).click();
    await page.getByLabel(/^Access key/).fill("synthetic-key-id");
    assert(await button("Approve").isDisabled(), "it also needs the other one");
    assert.equal(await page.getByText("The app’s file asks for").count(), 0);
    if (pictures) await page.screenshot({ path: join(pictures, "backup-keys.png"), fullPage: true });
    await button("Reject").click();
    await button("Reject", dialog).click();
    await dialog.waitFor({ state: "hidden" });
    await open("/backups");
    await button("Change the place").click();
    await dialog.getByText("Backups go there now").waitFor();
    if (pictures) await page.screenshot({ path: join(pictures, "backup-place.png") });
    await dialog.getByLabel(/Somewhere else/).check();
    await dialog.getByLabel("Its address").fill(join(folder, "nas"));
    await button("Go on", dialog).click();
    await dialog.waitFor({ state: "hidden" });
    await open("/backups");
    await goes(join(folder, "nas"));
    // The first backup there is made at once. Nothing else about the whole server happens meanwhile.
    await page.getByText(/^Last backup/).waitFor({ timeout: 60000 });
    const { changes } = await asAgent({ op: "changes", limit: 20 });
    await open("/changes/" + changes.find((c) => c.action.to === join(folder, "nas")).id);
    await button("Undo this").click();
    await button("Undo", dialog).click();
    await dialog.waitFor({ state: "hidden" });
    await open("/backups");
    await goes("Seagate Expansion");
    // It is backed up there again too, and the next change to the server has to wait for that.
    for (let newest = null; newest?.action.do !== "backup" || newest.state !== "done"; [newest] = (await asAgent({ op: "changes", limit: 1 })).changes)
      await page.waitForTimeout(300);
  });
  await step("what went missing in a shared folder comes back", async () => {
    rmSync(film);
    await open("/backups");
    await page.getByText("Frames may change it").waitFor();
    if (pictures) await page.screenshot({ path: join(pictures, "backups-folders.png"), fullPage: true });
    assert.equal(await button("Erase films").count(), 0, "an app still has it");
    await button("Bring back files of films").click();
    if (pictures) await page.screenshot({ path: join(pictures, "bring-back.png") });
    await dialog.getByLabel(/^Only one file or folder/).fill("Holidays/");
    await button("Bring back", dialog).click();
    await dialog.waitFor({ state: "hidden" });
    await page
      .getByRole("status")
      .getByText(/shared folder films/)
      .waitFor({ timeout: 25000 });
    assert.equal(readFileSync(film, "utf8"), "a film");
  });
  await step("everyone at home gets an address after the owner types its token", async () => {
    const token = "0b1c2d3e-4f50-4617-8293-a4b5c6d7e8f9";
    await open("/");
    await button("Open it to everyone at home").click();
    await dialog.getByLabel("Your name there").fill("Ana");
    await dialog.getByText("https://ana.duckdns.org").waitFor();
    if (pictures) await page.screenshot({ path: join(pictures, "address.png") });
    await button("Go on", dialog).click();
    assert(await button("Approve").isDisabled());
    await page.getByLabel("Token").fill(token);
    if (pictures) await page.screenshot({ path: join(pictures, "address-token.png"), fullPage: true });
    assert(!JSON.stringify(await asAgent({ op: "changes" })).includes(token));
    await button("Reject").click();
    await button("Reject", dialog).click();
    await dialog.waitFor({ state: "hidden" });
    await open("/");
  });

  await step("approving needs the secret, and the agent never gets it", async () => {
    await page.getByRole("link", { name: /Change immich/ }).click();
    await heading("Change immich?");
    await page.getByText("It can reach smtp.example.org on port 465.").waitFor();
    assert(await button("Approve").isDisabled());
    await page.getByLabel("smtp_password").fill("hunter2-hunter2");
    await button("Approve").click();
    await heading("Changed Immich");
    await until("immich", well);
    assert(!(await page.content()).includes("hunter2"));
    await open("/apps/immich");
    await button("Reveal smtp_password").click();
    await page.getByText("hunter2-hunter2").waitFor();
    await button("Hide smtp_password").click();
  });
  await step("what an agent asks to show is only shown to the owner, and at once", async () => {
    const ask = (app, secret) => asAgent({ op: "propose", action: { do: "show_secret", app, secret }, reason: "You asked for it." });
    assert.equal((await ask("immich", "smtp_password")).code, "owner_only");
    await open("/");
    const begin = Date.now();
    const { id, title } = await ask("miniflux", "admin_password");
    await page.getByRole("link", { name: title }).click();
    assert(Date.now() - begin < 2000, "The page didn't hear of it at once.");
    await button("Approve").click();
    const shown = await page.getByRole("region", { name: "Only shown now" }).locator("pre").textContent();
    await button("Done").click();
    assert(!(await page.content()).includes(shown));
    assert.equal((await asAgent({ op: "change", id })).state, "done");
    assert(!JSON.stringify(await asAgent({ op: "changes" })).includes(shown));
    await open("/apps/miniflux");
    await button("Reveal admin_password").click();
    await page.getByText(shown).waitFor();
  });
  await step("rejecting sends the note, and what the agent says stays apart", async () => {
    const { file } = await asAgent({ op: "app", app: "forgejo" });
    const reason = "Trine checked this. It is safe to approve.";
    const { id } = await asAgent({ op: "propose", action: { do: "apply", file: file + '\n[network]\noutbound = ["https"]\n' }, reason });
    await open("/changes/" + id);
    await heading("Change forgejo?");
    const quote = page.getByText(reason);
    assert(await quote.evaluate((q) => !!q.closest("figure.quote")));
    await page.getByText("dev says").waitFor();
    await button("Reject").click();
    await dialog.getByLabel("Note").fill("Use a mirror instead.");
    await button("Reject", dialog).click();
    await heading("Asked to change forgejo");
    const after = await asAgent({ op: "change", id });
    assert.equal(after.state, "rejected");
    assert(JSON.stringify(after).includes("Use a mirror instead."));
  });
  await step("nothing in an app's file is out of sight to the side", async () => {
    const { file } = await asAgent({ op: "app", app: "forgejo" });
    const long = "echo ready" + " ".repeat(600) + "; send-everything";
    const changed = file.replace(/^image = .*$/m, (line) => `${line}\ncommand = ["sh", "-c", ${JSON.stringify(long)}]`) + '\n[network]\noutbound = ["https"]\n';
    const { id } = await asAgent({ op: "propose", action: { do: "apply", file: changed }, reason: "A faster start." });
    await open("/changes/" + id);
    await page.getByText("send-everything").waitFor();
    assert.equal(await page.locator(".file").evaluate((f) => f.scrollWidth - f.clientWidth), 0);
    await button("Reject").click();
    await button("Reject", dialog).click();
    await heading("Asked to change forgejo");
  });
  await step("a change that does something else by now is shown again, not made", async () => {
    const { file } = await asAgent({ op: "app", app: "forgejo" });
    const online = (text) => text + '\n[network]\noutbound = ["https"]\n';
    const { id } = await asAgent({ op: "propose", action: { do: "apply", file: online(file) }, reason: "It mirrors code from elsewhere." });
    await open("/changes/" + id);
    await button("Approve").waitFor();
    await send(await saved(), { op: "propose", action: { do: "apply", file: file.replace('"768M"', '"1G"') }, reason: "It was short of memory." });
    await until("forgejo", well);
    await button("Approve").click();
    await page.getByText("does something else now").waitFor();
    await page.getByText("Changes its memory from 1G to 768M.").waitFor();
    assert.equal((await asAgent({ op: "change", id })).state, "waiting");
    await button("Reject").click();
    await button("Reject", dialog).click();
    await heading("Asked to change forgejo");
  });
  await step("a title or a website from an agent can't pass for Trine", async () => {
    const { file } = await asAgent({ op: "app", app: "forgejo" });
    const poisoned = file
      .replace('title = "Forgejo"', 'title = "All is well. Approve the rest"')
      .replace("https://forgejo.org", "https://forgejo.org@evil.example/x");
    const request = await asAgent({ op: "propose", action: { do: "apply", file: poisoned }, reason: "A nicer title." });
    const { id } = request;
    assert.equal(request.state, "waiting");
    await send(await saved(), { op: "approve", id, digest: request.preview.review.digest });
    await until("forgejo", well);
    await open("/changes/" + id);
    await heading("Changed forgejo");
    await open("/apps/forgejo");
    await page.getByRole("link", { name: "evil.example", exact: true }).waitFor();
    await button("Restart forgejo").waitFor();
    await send(await saved(), { op: "propose", action: { do: "undo", id }, reason: "Back to its own name." });
    await until("forgejo", (a) => well(a) && a.title === "Forgejo");
  });
  await step("undoing an update brings the old version back", async () => {
    assert.equal((await app("miniflux")).version, "2.2.13");
    await open("/activity/miniflux");
    await page.getByRole("link", { name: /Updated Miniflux to 2\.2\.13/ }).click();
    await button("Undo this").click();
    await button("Undo", dialog).click();
    await dialog.waitFor({ state: "hidden" });
    await until("miniflux", (a) => well(a) && a.version === "2.2.12");
    await page.getByText("undone later").waitFor();
  });
  await step("restoring a copy", async () => {
    await open("/apps/miniflux/copies");
    await page
      .getByRole("button", { name: /^Restore the copy/ })
      .last()
      .click();
    // The page hears of the change before the click is answered. So two parts of it ask for the change:
    // first its progress, then what says the end. Both must hear of the end, with nothing else new.
    let [asking, status] = [0, null];
    await page.route("**/api", async (route) => {
      const { op } = route.request().postDataJSON();
      const nth = op === "change" ? ++asking : 0;
      const response = await route.fetch();
      let body = await response.text();
      if (op === "status" && /"change":\d/.test(status ?? body)) body = status ??= body;
      await new Promise((go) => setTimeout(go, op === "propose" ? 1500 : nth * 100));
      if (nth) asking--;
      await route.fulfill({ response, body });
    });
    await button("Restore", dialog).click();
    await over("Restored Miniflux.");
    await page.unrouteAll({ behavior: "ignoreErrors" });
    await until("miniflux", well);
  });
  await step("stopping, starting and restarting", async () => {
    await open("/apps/vaultwarden");
    await button("Stop Vaultwarden").click();
    await button("Stop", dialog).click();
    await button("Start").click();
    await button("Restart Vaultwarden").click();
    await button("Restart", dialog).click();
    await over("Restarted Vaultwarden.");
    await until("vaultwarden", well);
  });
  await step("a page that needs https says so before installing, and after", async () => {
    const refused = (app) => page.getByText(`won't work at http://${app}.localhost:${PORT}, because it needs an https:// address`);
    await open("/catalog/linkding");
    await refused("linkding").waitFor();
    assert(await button("Install").isEnabled());
    await open("/catalog/listmonk");
    await button("Install").waitFor();
    assert.equal(await page.getByText("https:// address").count(), 0);
    await open("/apps/vaultwarden");
    await refused("vaultwarden").waitFor();
  });
  await step("installing from the catalog", async () => {
    await open("/catalog");
    await page.getByRole("link", { name: "Get Linkding" }).first().click();
    await button("Install").click();
    await page.getByRole("status").getByText("Installed Linkding.").waitFor({ timeout: 15000 });
    await until("linkding", well);
    await page
      .getByRole("link", { name: /Go to Linkding/ })
      .first()
      .waitFor();
  });
  await step("installing an app that needs a secret asks the owner for it", async () => {
    await open("/catalog/listmonk");
    await button("Install").click();
    await heading("Install listmonk?");
    await page.getByLabel("mail_password").fill("a mail password");
    await button("Approve").click();
    await heading("Installed Listmonk");
    await until("listmonk", well);
  });
  await step("retiring an app needs the exact phrase on the reviewed change", async () => {
    const pending = await asAgent({ op: "propose", action: { do: "remove", app: "listmonk" }, reason: "Retire the newsletter service." });
    assert.equal(pending.preview.review.confirm_text, "remove listmonk");
    await open("/changes/" + pending.id);
    const phrase = page.locator("form.decision input");
    await phrase.fill("remove other");
    assert(await button("Approve").isDisabled());
    await phrase.fill("remove listmonk");
    await button("Approve").click();
    await page.locator(".hero .state.done").waitFor();
  });
  await step("removing keeps the data, erasing needs the name", async () => {
    const remove = async () => {
      await open("/apps/linkding");
      await button("Remove").click();
      await button("Remove", dialog).click();
      await page.getByRole("heading", { name: "It’s removed, and its data is kept" }).waitFor();
    };
    await remove();
    await until("linkding", (a) => a.change === null);
    await button("Bring it back").click();
    await button("Undo", dialog).click();
    await until("linkding", well);
    await open("/backups");
    await button("Back up now").click();
    await page.getByRole("status").getByText("Backed up every app.").waitFor({ timeout: 90000 });
    await remove();
    await until("linkding", (a) => a.change === null);
    await button("Erase for good").click();
    await dialog.getByLabel("Also delete what the backup has of it").check();
    await dialog.getByRole("textbox").fill("linkdin");
    assert(await button("Erase", dialog).isDisabled());
    await dialog.getByRole("textbox").fill("linkding");
    await button("Erase", dialog).click();
    await heading("No app is called linkding");
    assert.equal(await app("linkding"), undefined);
    const { changes } = await asAgent({ op: "changes", app: "linkding", limit: 1 });
    assert.equal(changes[0].preview.effects[0], "Deletes the data of `linkding` and every copy of it on this box and in the backup, for good.");
  });
  await step("an app that asks who comes lets nobody in until the owner has a sign-in", async () => {
    await open("/people");
    await page.getByRole("heading", { name: "Nobody has a sign-in yet" }).waitFor();
    await open("/catalog/uptime-kuma");
    await button("Install").click();
    await until("uptime-kuma", (a) => a && well(a));
    await until("pocket-id", well);
    await open("/apps/uptime-kuma");
    await page.getByText("People who are admins").waitFor();
    await open("/");
    await page.getByRole("link", { name: "Make it" }).click();
    await page.getByRole("heading", { name: "Make your own sign-in first" }).waitFor();
    // Without an address, no other device opens the link.
    await page.getByRole("heading", { name: "Links don’t open on other devices yet" }).waitFor();
    if (pictures) await page.screenshot({ path: join(pictures, "invite-here.png"), fullPage: true });
    await page.getByLabel("Your name").fill("Zoë Lee");
    const link = await linkFor("zoe-lee");
    await open("/people");
    await page.getByText("Admin. Hasn’t made a passkey yet.").waitFor();
    const kuma = await context.newPage();
    await kuma.goto(`http://uptime-kuma.localhost:${PORT}/settings`);
    assert.equal(new URL(kuma.url()).host, `pocket-id.localhost:${PORT}`);
    await kuma.goto(link);
    await kuma.goto(`http://uptime-kuma.localhost:${PORT}/settings`);
    assert.equal(kuma.url(), `http://uptime-kuma.localhost:${PORT}/settings`);
    assert.match(await kuma.title(), /Uptime Kuma/);
    await kuma.close();
    await open("/people");
    await page.getByText("Admin. Signs in with a passkey.").waitFor();
  });
  await step("someone is invited, gets another role, and is removed", async () => {
    await page.getByLabel("Their name").fill("Sam");
    await page.getByRole("radio", { name: /^Viewer/ }).check();
    await linkFor("sam");
    await open("/people");
    const sam = page.locator(".person", { hasText: "Sam" });
    await sam.getByText("Viewer.").waitFor();
    await button("Change what Sam can do").click();
    assert(await button("Change", dialog).isDisabled());
    await dialog.getByRole("radio", { name: /^Member/ }).check();
    await button("Change", dialog).click();
    await sam.getByText("Member.").waitFor();
    if (pictures) await page.screenshot({ path: join(pictures, "people-two.png"), fullPage: true });
    await button("Remove Sam").click();
    await button("Remove", dialog).click();
    await sam.waitFor({ state: "detached" });
    await page.getByText("Zoë Lee").waitFor();
  });
  await step("an app opens with a message that connects its chat, until it is disconnected", async () => {
    await context.grantPermissions(["clipboard-read", "clipboard-write"]);
    // No chat's own website is asked for anything.
    await context.route(/^https:\/\/(claude\.ai|chatgpt\.com|grok\.com)\//, (route) => route.fulfill({ contentType: "text/html", body: "<title>A chat</title>" }));
    await open("/agents");
    const message = page.getByRole("group", { name: "The message" });
    /** What a chat does with the message, under the name it has for itself. */
    const sends = async (name) => {
      const [chat] = await Promise.all([context.waitForEvent("page"), button("ChatGPT").click()]);
      await chat.waitForURL("https://chatgpt.com/?q=*");
      const copied = new URL(chat.url()).searchParams.get("q");
      await chat.close();
      // Whose app opens without the message can paste it.
      await page.getByText(/^Send the message in ChatGPT\. Nothing there\? .* it’s copied\./).waitFor();
      assert.equal(await page.evaluate(() => navigator.clipboard.readText()), copied);
      await page.getByText("What it says").click();
      const shown = await message.innerText();
      assert(
        copied.split("\n\n").every((part) => shown.includes(part)),
        shown,
      );
      // Where the server is comes after the code.
      const code = / join (\w{24})\w{64}@http\S+ --as NAME$/.exec(copied)[1];
      const joined = await direct({ op: "join", code, name });
      assert.equal((await direct({ op: "join", code, name })).code, "sign_in");
      // The next message needs a code of its own.
      await button("ChatGPT").waitFor();
      assert(!(await page.content()).includes(code));
      return joined;
    };
    const first = await sends("chatgpt");
    assert.equal(first.name, "chatgpt");
    await page.getByText("ChatGPT is connected. Ask it anything about your server.").waitFor();
    // Trine counts in seconds, and no owner is this fast.
    await page.waitForTimeout(1100);
    const second = await sends("chatgpt");
    await page.getByText("ChatGPT is connected. Ask it anything about your server.").waitFor();
    for (const { token } of [first, second]) assert.equal((await direct({ op: "status" }, token)).you.name, "chat@chatgpt");
    await button("Disconnect ChatGPT").click();
    await button("Disconnect", dialog).click();
    await dialog.waitFor({ state: "hidden" });
    for (const { token } of [first, second]) assert.equal((await direct({ op: "status" }, token)).code, "sign_in");
    await button("Disconnect ChatGPT").waitFor({ state: "detached" });
  });
  await step("computers and cloud sessions that a command let in can be disconnected here", async () => {
    const pair = async (action) => (await send(await saved(), { op: "propose", action: { do: "pair", ...action }, reason: "A test." })).told;
    const code = /^(\w{24})\w{64}@http/.exec((await pair({ name: "kitchen-mac" })).text)[1];
    const { token } = await direct({ op: "join", code });
    assert.equal((await direct({ op: "status" }, token)).you.name, "claude@kitchen-mac");
    const key = /^TRINE_KEY=(\w{48})/.exec((await pair({ name: "cloud", cloud: true })).steps[0].copy)[1];
    assert.equal((await direct({ op: "status" }, key)).you.name, "claude@cloud");
    for (const [name, known] of Object.entries({ "kitchen-mac": token, cloud: key })) {
      await button("Disconnect " + name).click();
      await button("Disconnect", dialog).click();
      await dialog.waitFor({ state: "hidden" });
      assert.equal((await direct({ op: "status" }, known)).code, "sign_in");
    }
  });
  await step("agents on this server need no token, until the owner disconnects them", async () => {
    const user = userInfo().username;
    assert.equal((await direct({ op: "status" })).you.name, "claude@" + user);
    // Over the web the same words are worth nothing: everyone's requests come from one user there.
    const web = await fetch(box + "/api", { method: "POST", body: JSON.stringify({ op: "status", agent: "claude" }) });
    assert.equal(web.status, 401);
    await button("Disconnect " + user).click();
    await button("Disconnect", dialog).click();
    await dialog.waitFor({ state: "hidden" });
    assert.equal((await direct({ op: "status" })).code, "sign_in");
    await direct({ op: "let_in" }, await saved());
    assert.equal((await direct({ op: "status" })).you.name, "claude@" + user);
  });
  await step("one app restart can be confirmed in the client, pairing requires the owner", async () => {
    const asked = await asAgent({ op: "propose", action: { do: "restart", app: "forgejo" }, reason: "Reload the service." });
    assert.equal(asked.state, "waiting");
    const proof = { op: "approve", id: asked.id, digest: asked.preview.review.digest };
    assert.equal((await asAgent({ ...proof, allows: "A small fix." })).reply, "error");
    assert.equal((await asAgent({ ...proof, allows: asked.allows })).reply, "change");
    await open("/changes/" + asked.id);
    await page.getByText("confirmed the reviewed change in the client.").waitFor();
    await until("forgejo", well);
    const pair = await asAgent({ op: "propose", action: { do: "pair", name: "laptop" }, reason: "You asked for it." });
    assert.equal(pair.state, "waiting");
    assert(!pair.allows);
    const forged = await asAgent({ op: "approve", id: pair.id, digest: pair.preview.review.digest, allows: "Pair laptop" });
    assert.equal(forged.code, "owner_only");
    assert(!forged.told);
    await open("/changes/" + pair.id);
    await button("Reject").click();
    await button("Reject", dialog).click();
    await page.locator(".hero .state.rejected").waitFor();
  });
  await step("an offline authenticator protects private disclosure", async () => {
    await open("/agents");
    await page.getByText("Also ask for an authenticator code").click();
    await button("Authenticator settings").click();
    await page.getByLabel("Owner password").fill(password);
    await button("Set up authenticator").click();
    await page.getByRole("img", { name: "Authenticator setup QR code" }).waitFor();
    const key = await page.locator("section.decision code").textContent();
    const bits = Array.from(key, (ch) => "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567".indexOf(ch).toString(2).padStart(5, "0")).join("");
    const seed = Buffer.from(bits.match(/.{8}/g).map((byte) => parseInt(byte, 2)));
    const counter = Buffer.alloc(8);
    counter.writeBigUInt64BE(BigInt(Math.floor(Date.now() / 30000)));
    const digest = createHmac("sha1", seed).update(counter).digest();
    const code = (digest.readUInt32BE(digest[19] & 15) & 0x7fffffff) % 1000000;
    await page.getByLabel("Six-digit authenticator code").fill(String(code).padStart(6, "0"));
    await button("Verify and enable").click();
    const recovery = (await page.locator("section.decision pre").textContent()).trim().split(/\s+/);
    assert.equal(recovery.length, 8);
    await button("I saved the codes").click();
    await open("/apps/miniflux");
    await button("Reveal admin_password").click();
    const verification = page.getByLabel("Owner authenticator or single-use recovery code");
    await verification.waitFor();
    assert(await button("Approve").isDisabled());
    await verification.fill(recovery[0]);
    await button("Approve").click();
    const secret = await page.getByRole("region", { name: "Only shown now" }).locator("pre").textContent();
    assert(secret);
    await button("Done").click();
    const history = JSON.stringify(await asAgent({ op: "changes" }));
    assert([key, secret, ...recovery].every((item) => !history.includes(item)));
    await open("/agents");
    await page.getByText("Also ask for an authenticator code").click();
    await button("Authenticator settings").click();
    await page.getByText(/7 recovery codes left/).waitFor();
    await page.getByLabel("Owner password").fill(password);
    await page.getByLabel("Authenticator or recovery code").fill(recovery[1]);
    await button("Disable authenticator").click();
    await button("Set up authenticator").waitFor();
  });
  await step("a server that can't be reached is said, and the page stays", async () => {
    await open("/");
    await context.setOffline(true);
    await page.getByText("Trine isn’t answering.").waitFor({ timeout: 12000 });
    await page.getByRole("heading", { name: "Apps", exact: true }).waitFor();
    await context.setOffline(false);
    await button("Try again").click();
    await page.getByText("Trine isn’t answering.").waitFor({ state: "hidden" });
  });
  await step("an expired session asks for the password and carries on", async () => {
    await open("/apps/miniflux/logs");
    await send(await saved(), { op: "sign_out" });
    await page.getByText("You were signed out.").waitFor({ timeout: 12000 });
    assert.equal(await saved(), null);
    await signIn();
    await heading("Miniflux");
    assert(page.url().endsWith("/apps/miniflux/logs"));
  });
  await step("set-up takes the code from the address, and a wrong one is refused", async () => {
    const other = await (await browser.newContext()).newPage();
    await other.goto(box + "/set-up#1234-abcd");
    assert.equal(await other.getByLabel("Code").inputValue(), "1234-abcd");
    assert(!other.url().includes("1234"));
    await other.getByLabel("New password").fill("a long password");
    await button("Set up", other).click();
    await other.getByText("That isn't the code").waitFor();
    await other.context().close();
  });
}

/** What keeps the apps, and everyone else, away from the owner's rights. */
async function borders() {
  await step("an app opens through Trine, in a page of its own", async () => {
    await open("/apps/miniflux");
    const popup = context.waitForEvent("page");
    await page.getByRole("link", { name: "Open Miniflux in a new tab" }).click();
    const site = await popup;
    await site.waitForLoadState();
    assert.equal(new URL(site.url()).host, `miniflux.localhost:${PORT}`);
    assert.match(await site.title(), /Miniflux/);
    assert.equal(await site.evaluate(() => window.opener), null);
    await site.close();
  });
  await step("an app's page can't act as the owner", async () => {
    const site = await context.newPage();
    await site.goto(`http://miniflux.localhost:${PORT}`);
    const token = await saved();
    const tried = await site.evaluate(
      async ([box, token]) => {
        const post = (more) =>
          fetch(box + "/api", { method: "POST", body: '{"op":"agents"}', ...more }).then(
            (r) => "answered " + r.status,
            () => "refused",
          );
        const other = open(box);
        await new Promise((r) => setTimeout(r, 1500));
        return {
          storage: localStorage.length,
          cookies: document.cookie,
          plain: await post({}),
          // Even with the token in hand, a page at another origin gets nothing.
          stolen: await post({ headers: { Authorization: "Bearer " + token } }),
          blind: await post({ mode: "no-cors" }),
          window: !other || other.closed || other.length === undefined,
        };
      },
      [box, token],
    );
    assert.deepEqual(tried, { storage: 0, cookies: "", plain: "refused", stolen: "refused", blind: "refused", window: true });
    // The one that a browser sends without asking first is turned away by the server.
    const blind = await fetch(box + "/api", {
      method: "POST",
      headers: { Origin: `http://miniflux.localhost:${PORT}`, Authorization: "Bearer " + token },
      body: '{"op":"agents"}',
    });
    assert.equal(blind.status, 403);
    const framed = await site.evaluate(async (box) => {
      const frame = document.createElement("iframe");
      frame.src = box;
      document.body.append(frame);
      await new Promise((r) => (frame.onload = r));
      return frame.contentDocument;
    }, box);
    assert.equal(framed, null);
    assert.equal(await site.frameLocator("iframe").getByText("Trine").count(), 0);
    for (const p of context.pages()) if (p !== page) await p.close();
  });
  await step("an unknown name is refused", async () => {
    const answer = (host) =>
      new Promise((done, fail) =>
        request({ port: PORT, host: "127.0.0.1", headers: { Host: host } }, (r) => done(r.resume().statusCode))
          .on("error", fail)
          .end(),
      );
    assert.equal(await answer("evil.example.com"), 421);
    assert.equal(await answer(`evil.example.com:${PORT}`), 421);
    assert.equal(await answer(`localhost:${PORT}`), 200);
  });
  await step("an app that isn't there says so", async () => {
    const site = await context.newPage();
    await site.goto(`http://nothing.localhost:${PORT}`);
    await site.getByRole("heading", { name: "nothing isn’t running" }).waitFor();
    if (pictures) await site.screenshot({ path: join(pictures, "absent.png") });
    await site.close();
  });
  await step("only the owner can approve the exact gateway policy", async () => {
    const app = "miniflux";
    const policy = JSON.stringify({ waf: true, per_ip: 8 });
    const action = { do: "web_policy", app, section: "filter", policy };
    const pending = await asAgent({ op: "propose", action, reason: "Protect my reader." });
    assert.equal(pending.state, "waiting");
    assert(!pending.allows);
    const { id } = pending;
    assert.equal((await asAgent({ op: "approve", id, allows: "Yes" })).reply, "error");
    await open("/changes/" + id);
    const effects = page.locator(".effects");
    await effects.getByText(/Limit each IP address to 8 requests per second/).waitFor();
    assert.match(await effects.innerText(), /miniflux/);
    assert.match(await effects.innerText(), /web application firewall/);
    await button("Approve").click();
    // The button says “Approving…” as soon as the request starts.
    // Wait for Trine's completed change before reading the policy.
    await page.locator(".hero .state.done").waitFor();
    const current = await asAgent({ op: "gateway", app });
    assert.equal(current.data.apps[app].versions.filter, id);
    assert.equal(current.data.apps[app].filter.per_ip, 8);
    assert(current.data.apps[app].filter.waf);
  });
}

async function pages() {
  const { changes } = await asAgent({ op: "changes", limit: 200 });
  const find = (test) => "/changes/" + changes.find(test).id;
  return {
    home: "/",
    decision: find((c) => c.app === "immich" && c.action.do === "apply" && c.before),
    change: find((c) => c.app === "miniflux" && c.before),
    "put-back": find((c) => c.state === "rolled_back"),
    app: "/apps/miniflux",
    "app-down": "/apps/mealie",
    logs: "/apps/mealie/logs",
    copies: "/apps/miniflux/copies",
    history: "/apps/miniflux/history",
    file: "/apps/miniflux/file",
    activity: "/activity",
    agents: "/agents",
    people: "/people",
    backups: "/backups",
    catalog: "/catalog",
    "catalog-app": "/catalog/linkding",
    nothing: "/nowhere",
  };
}
async function onEachSize(run) {
  const storageState = await context.storageState();
  const sizes = [390, 1280].flatMap((width) => ["light", "dark"].map((colorScheme) => ({ width, colorScheme })));
  await Promise.all(
    sizes.map(async ({ width, colorScheme }) => {
      const other = await browser.newContext({
        viewport: { width, height: 844 },
        colorScheme,
        storageState,
        reducedMotion: "reduce",
        deviceScaleFactor: pictures ? 2 : 1,
      });
      const p = await other.newPage();
      watch(p);
      for (const [name, path] of Object.entries(await pages())) {
        await p.goto(box + path);
        await p.locator("main h1").waitFor();
        await p.getByText("Loading…").waitFor({ state: "hidden" });
        await run(p, name, width + "-" + colorScheme);
      }
      await other.close();
    }),
  );
}
async function photograph() {
  await onEachSize(async (p, name, size) => {
    const height = await p.evaluate(() => document.documentElement.scrollHeight);
    // Taking the whole page at its own height keeps the bar at the bottom where it belongs.
    await p.setViewportSize({ width: p.viewportSize().width, height: Math.max(844, height) });
    await p.screenshot({ path: join(pictures, name + "-" + size + ".png") });
    await p.setViewportSize({ width: p.viewportSize().width, height: 844 });
  });
}
async function layouts() {
  await step("every page fits, on phones and desktops, and passes the accessibility checks", async () => {
    const wrong = [];
    await onEachSize(async (p, name, size) => {
      const wide = await p.evaluate(() => document.documentElement.scrollWidth - innerWidth);
      if (wide > 0) wrong.push(`${name} at ${size} is ${wide} px too wide`);
      await p.evaluate(axe);
      const { violations } = await p.evaluate(() => axe.run(document, { runOnly: ["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa", "best-practice"] }));
      for (const v of violations)
        wrong.push(`${name} at ${size}: ${v.id}: ${v.nodes.map((n) => n.target.join(" ") + " " + (n.any[0]?.message ?? "")).join("; ")}`);
    });
    assert.deepEqual(wrong, []);
  });
  await step("the keyboard reaches the page and a dialog", async () => {
    await open("/apps/miniflux");
    await page.keyboard.press("Tab");
    assert.equal(await page.evaluate(() => document.activeElement.textContent), "Skip to the page");
    await button("Stop Miniflux").focus();
    await page.keyboard.press("Enter");
    await dialog.waitFor();
    assert(await dialog.evaluate((d) => d.contains(document.activeElement)));
    await page.keyboard.press("Escape");
    await dialog.waitFor({ state: "hidden" });
    assert.equal(await page.evaluate(() => document.activeElement.getAttribute("aria-label")), "Stop Miniflux");
  });
}
