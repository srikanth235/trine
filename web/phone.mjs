// Goes through the page for the owner's phone as an owner would, against `trine dev --demo` and a relay on
// this computer. The browser has a pretend fingerprint sensor.
//   cargo build && cargo build -p trine-door --example relay && cd web && pnpm test:phone
// `node phone.mjs FOLDER` also saves a picture of every screen there.
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { createHmac } from "node:crypto";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { extname, join } from "node:path";

const require = createRequire(import.meta.url);
const { chromium, devices } = require("playwright");
const readPicture = require("jsqr");
const axe = readFileSync(require.resolve("axe-core/axe.min.js"), "utf8");
const pictures = process.argv[2];
if (pictures) mkdirSync(pictures, { recursive: true });

const PORT = 7496;
const [relayPort, sitePort] = [PORT - 1, PORT - 2];
const box = `http://localhost:${PORT}`;
const relay = `http://localhost:${relayPort}`;
// Below a folder, as on GitHub Pages.
const site = `http://localhost:${sitePort}/trine/`;
const folder = mkdtempSync(join(tmpdir(), "trine-phone-"));
const program = (name) => join(import.meta.dirname, "../target/debug", name);

const released = readFileSync(join(import.meta.dirname, "phone/index.html"), "utf8").replaceAll("&#39;", "'");
assert.match(released, /connect-src 'self' https:\/\/\*\.iroh\.link wss:\/\/\*\.iroh\.link;/);
// The same page once more, for the relay on this computer.
execFileSync("npx", ["vite", "build", "--config", "vite.phone.ts", "--outDir", join(folder, "page"), "--logLevel", "warn"], {
  cwd: import.meta.dirname,
  env: { ...process.env, TRINE_RELAY: relay },
  stdio: "inherit",
});
const kinds = { ".html": "text/html", ".js": "text/javascript", ".css": "text/css", ".wasm": "application/wasm", ".svg": "image/svg+xml" };
let away = false;
let edit = (text) => text;
const website = createServer((request, answer) => {
  const { pathname } = new URL(request.url, site);
  const name = pathname === "/trine/" ? "index.html" : pathname.slice("/trine/".length);
  try {
    if (away) throw Error("away");
    let file = readFileSync(join(folder, "page", name));
    if (/html$|js$/.test(name)) file = edit(String(file));
    answer.writeHead(200, { "Content-Type": kinds[extname(name)] ?? "application/octet-stream" }).end(file);
  } catch {
    answer.writeHead(404).end();
  }
}).listen(sitePort, "127.0.0.1");

// A proxy that leads out of this network has no business here.
const env = Object.fromEntries(Object.entries(process.env).filter(([name]) => !/^https?_proxy$/i.test(name)));
const running = [];
const start = (name, args, ready) =>
  new Promise((go, fail) => {
    const child = spawn(program(name), args, { cwd: folder, env, stdio: ["ignore", "pipe", "inherit"] });
    running.push(child);
    let text = "";
    child.stdout.on("data", (part) => (text += part).includes(ready) && go(text));
    child.on("error", fail);
    child.on("exit", () => fail(Error(name + " ended: " + text)));
  });
let browser;
const errors = [];
/** What doesn't fit or read well. The end shows it all at once. */
const wrong = [];
const camera = join(folder, "camera.y4m");

const step = async (name, run) => {
  const begin = Date.now();
  try {
    await run();
    console.log("ok   " + name + " (" + ((Date.now() - begin) / 1000).toFixed(1) + " s)");
  } catch (e) {
    console.log("FAIL " + name);
    const pages = browser.contexts().flatMap((c) => c.pages());
    if (pictures) await Promise.all(pages.map((p, i) => p.screenshot({ path: join(pictures, `failed-${i}.png`) }).catch(() => {})));
    throw e;
  }
};
const button = (name, page) => page.getByRole("button", { name, exact: true });
const heading = (name, page) => page.getByRole("heading", { level: 1, name }).waitFor();
const watch = (p, own) => {
  p.setDefaultTimeout(15000);
  p.on("pageerror", (e) => errors.push(e.message));
  p.on("console", (m) => m.type() === "error" && !/Failed to load resource/.test(m.text()) && errors.push(m.text()));
  p.on("request", (r) => {
    if (!own.includes(new URL(r.url()).host)) errors.push("A request to " + r.url());
  });
};
const send = async (token, body) => {
  const reply = await fetch(box + "/api", { method: "POST", headers: { Authorization: "Bearer " + token }, body: JSON.stringify(body) });
  return { status: reply.status, ...(await reply.json()) };
};
let [password, agentToken, ownerToken] = [];
const asAgent = (body) => send(agentToken, body);
const asOwner = (body) => send(ownerToken, body);
/** A serious change that waits for the owner. */
const asks = async (action = { do: "show_secret", app: "miniflux", secret: "admin_password" }) => {
  const change = await asAgent({ op: "propose", action, reason: "You asked for it." });
  assert.equal(change.state, "waiting", JSON.stringify(change));
  assert.equal(change.preview.review.risk_tier, "t3");
  return change;
};
const state = async (id) => (await asAgent({ op: "change", id })).state;

/** A phone with a fingerprint sensor, or without some of it. */
async function phone({ device = "Pixel 7", sensor = {} } = {}) {
  const context = await browser.newContext({ ...devices[device], permissions: device === "Pixel 7" ? ["camera"] : [], deviceScaleFactor: 2, reducedMotion: "reduce" });
  const page = async () => {
    const p = await context.newPage();
    watch(p, [new URL(site).host, new URL(relay).host]);
    if (!sensor) return p;
    const cdp = await context.newCDPSession(p);
    await cdp.send("WebAuthn.enable", { enableUI: false });
    const options = { protocol: "ctap2", ctap2Version: "ctap2_1", transport: "internal", hasResidentKey: true, hasUserVerification: true, isUserVerified: true, hasPrf: true };
    const add = async () => (await cdp.send("WebAuthn.addVirtualAuthenticator", { options: { ...options, ...sensor } })).authenticatorId;
    let authenticatorId = await add();
    // This sensor sees a stranger's finger from now on. It never works again after that, so a new one has to
    // take its place, which knows no passkey.
    p.stranger = () => cdp.send("WebAuthn.setUserVerified", { authenticatorId, isUserVerified: false });
    p.newSensor = async () => {
      await cdp.send("WebAuthn.removeVirtualAuthenticator", { authenticatorId });
      authenticatorId = await add();
    };
    // The owner closes the next sheet without a finger. A browser says the same about both.
    p.closeSheet = () =>
      p.evaluate(() => {
        navigator.credentials.get = async () => {
          delete navigator.credentials.get;
          throw new DOMException("", "NotAllowedError");
        };
      });
    return p;
  };
  return { context, page, first: await page() };
}
const kept = (p) => p.evaluate(() => JSON.stringify(localStorage));
const signIn = async (p) => {
  await p.getByLabel("Your Trine password").fill(password);
  await button("Sign in", p).click();
};
/** As from a chat or an icon: not a page that was open already. */
const afresh = async (p, address) => {
  await p.goto("about:blank");
  await p.goto(address);
};
const open = async (p) => {
  await heading("Welcome back", p);
  await button("Open with fingerprint", p).click();
};

/** Fits, reads well and works with a screen reader: narrow or wide, light or dark, and with large text. */
async function looks(p, name) {
  const before = p.viewportSize();
  const tooWide = (width) =>
    p.evaluate((width) => {
      const cut = [...document.querySelectorAll("button, h1, h2, label, p")].filter((e) => e.clientWidth && e.scrollWidth > e.clientWidth + 1);
      return [document.documentElement.scrollWidth > width && "the page", ...cut.map((e) => e.textContent.slice(0, 40))].filter(Boolean);
    }, width);
  for (const width of [390, 320])
    for (const colorScheme of ["light", "dark"]) {
      await p.setViewportSize({ width, height: 844 });
      await p.emulateMedia({ colorScheme });
      await p.evaluate(axe);
      const { violations } = await p.evaluate(() => axe.run(document, { runOnly: ["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa", "best-practice"] }));
      const at = `${name} at ${width}-${colorScheme}`;
      for (const v of violations) wrong.push(`${at}: ${v.id}: ${v.nodes.map((n) => n.target.join(" ") + " " + (n.any[0]?.message ?? "")).join("; ")}`);
      for (const what of await tooWide(width)) wrong.push(`${at}: too wide: ${what}`);
      if (pictures) await p.screenshot({ path: join(pictures, `${name}-${width}-${colorScheme}.png`) });
      if (colorScheme === "dark") continue;
      // Someone who set their phone's text to twice its size.
      await p.evaluate(() => {
        const all = [...document.querySelectorAll("body *")].map((e) => [e, parseFloat(getComputedStyle(e).fontSize)]);
        for (const [e, size] of all) e.style.fontSize = 2 * size + "px";
      });
      for (const what of await tooWide(width)) wrong.push(`${at}, text twice as large: too wide: ${what}`);
      if (pictures) await p.screenshot({ path: join(pictures, `${name}-${width}-large.png`), fullPage: true });
      await p.evaluate(() => document.querySelectorAll("body *").forEach((e) => (e.style.fontSize = "")));
    }
  await p.emulateMedia({ colorScheme: "light" });
  await p.setViewportSize(before);
}

try {
  await start("examples/relay", [`127.0.0.1:${relayPort}`], "http://");
  const pages = join(import.meta.dirname, "dist");
  const said = await start("trine", ["dev", "--demo", "--port", String(PORT), "--pages", pages, "--relay", relay, "--phone-page", site], "The demo is ready.");
  password = /Password +(\S+)/.exec(said)[1];
  agentToken = /TRINE_TOKEN=(\S+)/.exec(said)[1];
  ownerToken = (await send("", { op: "sign_in", password })).token;
  const fake = ["--use-fake-ui-for-media-stream", "--use-fake-device-for-media-stream", "--use-file-for-fake-video-capture=" + camera];
  browser = await chromium.launch({ args: fake });
  await flows();
  assert.deepEqual([...errors, ...wrong], []);
  console.log("All passed.");
} finally {
  await browser?.close();
  website.close();
  for (const child of running) {
    child.removeAllListeners("exit");
    child.kill();
  }
  rmSync(folder, { recursive: true });
}

/** What a camera would see, 640 by 480: rows of `1` for dark and `0` for light. */
function film(rows) {
  const [width, height, cell] = [640, 480, Math.floor(480 / rows.length)];
  const light = Buffer.alloc(width * height, 235);
  rows.forEach((row, y) => {
    for (let x = 0; x < row.length * cell; x++)
      if (row[Math.floor(x / cell)] === "1") for (let i = 0; i < cell; i++) light[(y * cell + i) * width + x + 80] = 16;
  });
  const frame = Buffer.concat([Buffer.from("FRAME\n"), light, Buffer.alloc((width * height) / 2, 128)]);
  return Buffer.concat([Buffer.from(`YUV4MPEG2 W${width} H${height} F10:1 Ip A1:1 C420\n`), ...Array(10).fill(frame)]);
}

async function flows() {
  const desk = await (await browser.newContext({ viewport: { width: 1280, height: 860 }, deviceScaleFactor: 2 })).newPage();
  watch(desk, [new URL(box).host]);
  const { context, first: pixel } = await phone();
  let link;
  await step("the dashboard shows a picture for the owner's phone, and the same as a link", async () => {
    await desk.goto(box + "/agents");
    await desk.getByLabel("Password").fill(password);
    await button("Sign in", desk).click();
    assert(await desk.getByRole("radio", { name: /^Your phone/ }).isChecked());
    await desk.getByLabel("Name").fill("Pixel");
    await button("Show the code", desk).click();
    const shown = desk.getByRole("region", { name: "Only shown now" });
    link = await shown.locator(".command pre").textContent();
    assert(link.startsWith(site + "#pair="), link);
    await shown.getByText("It works once, for ten minutes.").waitFor();
    // Nothing may lie over it, wherever the page is scrolled to.
    const image = shown.getByRole("img", { name: "Code that connects your phone" });
    for (const block of ["start", "center", "end"]) {
      const free = await image.evaluate((svg, block) => {
        svg.scrollIntoView({ block });
        const { left, width, top, bottom } = svg.getBoundingClientRect();
        return [top + 2, bottom - 2].every((y) => svg.contains(document.elementFromPoint(left + width / 2, y)));
      }, block);
      assert(free, "Something covers the code");
    }
    const png = (await image.screenshot()).toString("base64");
    const seen = await pixel.evaluate(async (png) => {
      const bitmap = await createImageBitmap(new Blob([Uint8Array.from(atob(png), (c) => c.charCodeAt(0))]));
      const canvas = new OffscreenCanvas(bitmap.width, bitmap.height).getContext("2d");
      canvas.drawImage(bitmap, 0, 0);
      const { data, width, height } = canvas.getImageData(0, 0, bitmap.width, bitmap.height);
      return { data: [...data], width, height };
    }, png);
    assert.equal(readPicture(new Uint8ClampedArray(seen.data), seen.width, seen.height).data, link);
    if (pictures) await desk.screenshot({ path: join(pictures, "desk-code.png"), fullPage: true });
  });
  const code = link.split("#pair=")[1];
  const server = code.split("@")[0].slice(-64);

  await step("a computer is told that this page is for a phone", async () => {
    const other = await (await browser.newContext()).newPage();
    await other.goto(site + "#/changes/1");
    await heading("This page is for your phone", other);
    await other.getByText("Open this link on the phone that is connected to your server.").waitFor();
    await looks(other, "computer");
    await other.context().close();
  });
  await step("a browser that can't lock it says so before the code is used", async () => {
    for (const sensor of [null, { hasPrf: false }]) {
      const other = await phone({ sensor });
      await other.first.goto(link);
      if (sensor) await button("Connect with fingerprint", other.first).click();
      await heading("This browser can’t lock Trine", other.first);
      assert(!(await kept(other.first)).includes("credential"));
      if (sensor) await looks(other.first, "no-lock");
      await other.context.close();
    }
  });
  await step("an iPhone keeps the code in the address until Trine is on the home screen", async () => {
    const other = await phone({ device: "iPhone 15" });
    await other.first.goto(link);
    await heading("Keep Trine on your home screen", other.first);
    assert.equal(other.first.url(), link);
    assert.equal(await other.first.locator("link[rel=manifest]").count(), 0);
    await looks(other.first, "home-screen");
    await button("Go on in the browser instead", other.first).click();
    await heading("Connect this phone to your server", other.first);
    assert(!other.first.url().includes("pair"));
    // A link in a chat opens the browser, which doesn't know what the icon knows.
    const p = await other.page();
    await p.goto(site + "#/changes/17");
    await heading("This phone isn’t connected yet", p);
    await p.getByText("Is Trine on your home screen? Then open it from there.").waitFor();
    await looks(p, "not-connected");
    await other.context.close();
  });

  await step("the camera reads the code, and connecting takes the owner's finger", async () => {
    const image = desk.getByRole("img", { name: "Code that connects your phone" });
    const cells = await image.evaluate((svg) => [svg.viewBox.baseVal.width, svg.querySelector("path").getAttribute("d")]);
    const rows = Array.from({ length: cells[0] }, () => Array(cells[0]).fill("0"));
    for (const [, x, y] of cells[1].matchAll(/M(\d+) (\d+)h/g)) rows[y][x] = "1";
    writeFileSync(camera, film(rows));
    await pixel.goto(site);
    await heading("Scan the code on your server", pixel);
    await looks(pixel, "scan");
    await button("Open the camera", pixel).click();
    await heading("Connect this phone to your server", pixel);
    await looks(pixel, "connect");
    await pixel.stranger();
    await button("Connect with fingerprint", pixel).click();
    await pixel.getByRole("alert").getByText("That didn’t work. Try once more.").waitFor();
    assert(!(await kept(pixel)).includes("sealed"));
    await pixel.newSensor();
    await button("Connect with fingerprint", pixel).click();
    await heading("Sign in", pixel);
    await button("Shut out pixel", desk).waitFor();
    await button("Done", desk).click();
  });
  await step("the code works once", async () => {
    const other = await phone();
    await other.first.goto(site);
    await other.first.getByLabel("Or paste the link").fill(link);
    await button("Connect with fingerprint", other.first).click();
    await other.first.getByRole("alert").getByText("That code was used already").waitFor();
    assert(!(await kept(other.first)).includes("sealed"));
    await looks(other.first, "used-code");
    await button("Use another code", other.first).click();
    await heading("Scan the code on your server", other.first);
    await other.context.close();
  });
  await step("what the phone keeps can't be read, also before its owner signed in", async () => {
    const { "trine-phone": text, ...rest } = JSON.parse(await kept(pixel));
    assert.deepEqual(Object.keys(JSON.parse(text)).sort(), ["credential", "own", "passkey", "salt", "sealed"]);
    assert(!JSON.stringify(rest).includes(server) && !text.includes(server) && !text.includes("signedIn"));
    // Loading the page again loses nothing, although the code is used up.
    await pixel.reload();
    await open(pixel);
    await heading("Sign in", pixel);
    assert.equal(await pixel.getByText("You were signed out").count(), 0);
    await looks(pixel, "sign-in");
  });
  await step("the owner signs in with their password, and from then on with their finger", async () => {
    await pixel.getByLabel("Your Trine password").fill("wrong");
    await button("Sign in", pixel).click();
    await pixel.getByRole("alert").getByText("That isn't the password").waitFor();
    await signIn(pixel);
    await heading(/One thing needs a look/, pixel);
    await pixel.reload();
    await heading("Welcome back", pixel);
    await looks(pixel, "locked");
    await pixel.closeSheet();
    await open(pixel);
    await pixel.getByRole("alert").getByText("That didn’t work. Try once more.").waitFor();
    await open(pixel);
    await heading(/One thing needs a look/, pixel);
    assert.equal(await pixel.getByRole("link", { name: /^Open .* in a new tab$/ }).count(), 0);
    await looks(pixel, "home");
  });
  await step("the link from the chat opens that change behind the lock, and a finger approves it", async () => {
    const change = await asks();
    assert.equal(change.phone_link, `${site}#/changes/${change.id}`);
    const p = pixel;
    await afresh(p, change.phone_link);
    await open(p);
    await heading(change.title + "?", p);
    assert.equal(await p.getByLabel(/authenticator/).count(), 0);
    await looks(p, "change");
    await p.closeSheet();
    await button("Approve with fingerprint", p).click();
    await p.getByText("Nothing was approved. The change still waits for you.").waitFor();
    await looks(p, "change-kept");
    assert.equal(await state(change.id), "waiting");
    await button("Approve with fingerprint", p).click();
    await p.locator(".hero .state.done").waitFor();
    await p.getByText("The owner approved the reviewed change on pixel, with their fingerprint or face.").waitFor();
    assert(await p.getByRole("region", { name: "Only shown now" }).locator("pre").textContent());
    await looks(p, "approved");
    const after = await asAgent({ op: "change", id: change.id });
    assert.equal(after.state, "done");
    assert(!after.told);
    await desk.goto(box + "/changes/" + change.id);
    await desk.getByText("The owner approved the reviewed change on pixel").waitFor();
  });
  await step("a page that is open already goes to the next change it is sent to", async () => {
    const change = await asks({ do: "pair", name: "laptop" });
    await pixel.goto(change.phone_link);
    await heading(change.title + "?", pixel);
    await button("Reject", pixel).click();
    await button("Reject", pixel.getByRole("dialog")).click();
    await pixel.locator(".hero .state.rejected").waitFor();
    assert.equal(await state(change.id), "rejected");
  });
  await step("what the owner starts on the phone takes their finger too, when it is serious", async () => {
    await pixel.evaluate(() => (location.hash = "/apps/miniflux"));
    await button("Reveal admin_password", pixel).click();
    await button("Approve with fingerprint", pixel).click();
    const shown = pixel.getByRole("region", { name: "Only shown now" });
    assert(await shown.locator("pre").textContent());
    await button("Done", pixel).click();
    await pixel.evaluate(() => (location.hash = "/activity"));
    await pixel.getByText("You on pixel").first().waitFor();
    // A small thing goes ahead at once.
    await pixel.evaluate(() => (location.hash = "/apps/forgejo"));
    await button("Restart Forgejo", pixel).click();
    await button("Restart", pixel.getByRole("dialog")).click();
    await pixel.getByRole("status").getByText("Restarted Forgejo.").waitFor({ timeout: 25000 });
  });
  await step("after signing out the phone is still connected, and asks for the password", async () => {
    await pixel.locator(".connection").click();
    await button("Sign out", pixel).click();
    await heading("Sign in", pixel);
    await signIn(pixel);
    await pixel.locator(".shell main h1").waitFor();
  });
  await step("the page opens without its website, and a new one is taken at once", async () => {
    await pixel.waitForFunction(() => navigator.serviceWorker.controller);
    edit = (text) => text.replace("<body>", '<body data-page="new">');
    await pixel.goto(site + "?again");
    await pixel.locator("[data-page=new]").waitFor();
    away = true;
    await pixel.goto(site);
    await heading("Welcome back", pixel);
    away = false;
  });

  const second = await phone();
  const { version } = JSON.parse(readFileSync(join(import.meta.dirname, "package.json"), "utf8"));
  await step("a phone that isn't connected gets to the change after it is", async () => {
    // With an authenticator too, the owner needs both to sign in. It isn't asked for on the phone after that.
    const { data } = await asOwner({ op: "owner_factor", mode: "setup", password, code: "" });
    const code = () => {
      const bits = Array.from(data.key, (c) => "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567".indexOf(c).toString(2).padStart(5, "0")).join("");
      const seed = Buffer.from(bits.match(/.{8}/g).map((byte) => parseInt(byte, 2)));
      const counter = Buffer.alloc(8);
      counter.writeBigUInt64BE(BigInt(Math.floor(Date.now() / 30000)));
      const digest = createHmac("sha1", seed).update(counter).digest();
      return String((digest.readUInt32BE(digest[19] & 15) & 0x7fffffff) % 1000000).padStart(6, "0");
    };
    const { data: enabled } = await asOwner({ op: "owner_factor", mode: "enable", password, code: code() });
    const change = await asks();
    const p = second.first;
    // Its page is newer than the server.
    edit = (text) => text.replaceAll(version, "99.0.0");
    await p.goto(change.phone_link);
    await heading("This phone isn’t connected yet", p);
    // Its camera opens a page of its own. The passkey is made there.
    const tab = await second.page();
    await tab.goto(await phoneCode("tablet", enabled.recovery[0]));
    await button("Connect with fingerprint", tab).click();
    await heading("Sign in", tab);
    await signIn(tab);
    const field = tab.getByLabel("Authenticator or recovery code");
    await field.waitFor();
    await looks(tab, "sign-in-code");
    await field.fill("000000");
    await button("Sign in", tab).click();
    await tab.getByRole("alert").getByText(/Code unavailable/).waitFor();
    await field.fill(enabled.recovery[1]);
    await button("Sign in", tab).click();
    await heading(change.title + "?", tab);
    assert.equal(await tab.getByLabel(/authenticator/i).count(), 0);
    await button("Approve with fingerprint", tab).click();
    await tab.locator(".hero .state.done").waitFor();
    await tab.getByText(`Your server has Trine ${version}, and this page is made for 99.0.0.`).waitFor();
    await asOwner({ op: "owner_factor", mode: "disable", password, code: enabled.recovery[2] });
    await p.close();
    second.first = tab;
  });
  await step("the owner can disconnect the phone they are on", async () => {
    const p = second.first;
    await p.evaluate(() => (location.hash = "/agents"));
    await p.getByText("The phone you’re on.").waitFor();
    await looks(p, "agents");
    await button("Disconnect tablet", p).click();
    await button("Disconnect", p.getByRole("dialog")).click();
    await button("Approve with fingerprint", p).click();
    await heading("This phone was disconnected", p);
    assert(!(await kept(p)).includes("sealed"));
    await second.context.close();
  });
  await step("shutting the phone out from the dashboard ends it", async () => {
    await open(pixel);
    await pixel.locator(".shell main h1").waitFor();
    // Someone else has the phone in their hand, open.
    const change = await asks();
    await pixel.goto(change.phone_link);
    await pixel.stranger();
    await button("Approve with fingerprint", pixel).click();
    await pixel.getByText("Nothing was approved. The change still waits for you.").waitFor();
    assert.equal(await state(change.id), "waiting");
    await desk.goto(box + "/agents");
    await button("Shut out pixel", desk).click();
    await button("Shut out", desk.getByRole("dialog")).click();
    await heading("This phone was disconnected", pixel);
    await looks(pixel, "shut-out");
    assert(!(await kept(pixel)).includes("sealed"));
    await afresh(pixel, site);
    await heading("Scan the code on your server", pixel);
  });
  await context.close();
}
/** With an authenticator, showing a code is a serious change that waits for one. */
async function phoneCode(name, ownerCode) {
  const waiting = await asOwner({ op: "propose", action: { do: "pair", name, phone: true }, reason: "A test." });
  assert.equal(waiting.state, "waiting");
  const { told } = await asOwner({ op: "approve", id: waiting.id, digest: waiting.preview.review.digest, owner_code: ownerCode });
  return told.steps[0].copy;
}
