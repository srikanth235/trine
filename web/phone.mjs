// Goes through the page for the owner's phone as an owner would, against `trine dev --demo` and a relay on
// this computer. The browser has a pretend fingerprint sensor.
//   cargo build && cargo build -p trine-door --example relay && cd web && pnpm test:phone
// `node phone.mjs FOLDER` also saves a picture of every screen there.
import assert from "node:assert/strict";
import { execFileSync, spawn, spawnSync } from "node:child_process";
import { createHash, createHmac } from "node:crypto";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { createServer, request as ask } from "node:http";
import { createRequire } from "node:module";
import { connect } from "node:net";
import { tmpdir } from "node:os";
import { extname, join } from "node:path";

const require = createRequire(import.meta.url);
const { chromium, devices } = require("playwright");
const readPicture = require("jsqr");
const axe = readFileSync(require.resolve("axe-core/axe.min.js"), "utf8");
const pictures = process.argv[2];
if (pictures) mkdirSync(pictures, { recursive: true });

const PORT = 7706;
const [relayPort, sitePort, windowPort] = [PORT - 1, PORT - 2, PORT - 3];
const box = `http://localhost:${PORT}`;
const relay = `http://localhost:${relayPort}`;
// Below a folder, as on GitHub Pages.
const site = `http://localhost:${sitePort}/trine/`;
// Where that page shows apps: another website, as far as a browser is concerned.
const shows = `http://127.0.0.1:${windowPort}`;
const folder = mkdtempSync(join(tmpdir(), "trine-phone-"));
const program = (name) => join(import.meta.dirname, "../target/debug", name);

const released = readFileSync(join(import.meta.dirname, "phone/index.html"), "utf8").replaceAll("&#39;", "'");
assert.match(released, /connect-src 'self' https:\/\/\*\.iroh\.link wss:\/\/\*\.iroh\.link;/);
assert(!released.includes("frame-src"), "The released page shows apps at an address that isn't there");
// The same page once more, for the relay and the window on this computer.
execFileSync("npx", ["vite", "build", "--config", "vite.phone.ts", "--outDir", join(folder, "page"), "--logLevel", "warn"], {
  cwd: import.meta.dirname,
  env: { ...process.env, TRINE_RELAY: relay, TRINE_WINDOW: shows },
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
const windowSite = createServer((request, answer) => {
  const { pathname } = new URL(request.url, shows);
  const name = pathname === "/" ? "/index.html" : pathname;
  try {
    const file = readFileSync(join(folder, "window", name));
    answer.writeHead(200, { "Content-Type": kinds[extname(name)] }).end(file);
  } catch {
    answer.writeHead(404).end();
  }
}).listen(windowPort, "127.0.0.1");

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
const apps = [];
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
/** What an agent gets from one of Trine's commands. */
const typed = (...words) => {
  const socket = join(folder, "box/run/engine.sock");
  const options = { env: { ...env, HOME: folder, TRINE_SOCKET: socket, TRINE_TOKEN: agentToken } };
  // A change that waits for the owner is no failure here, though it ends with a status of its own.
  const answer = JSON.parse(spawnSync(program("trine"), [...words, "--json"], options).stdout);
  return answer.data ?? answer;
};

/** A phone with a fingerprint sensor, or without some of it. */
async function phone({ device = "Pixel 7", sensor = {} } = {}) {
  const context = await browser.newContext({ ...devices[device], permissions: device === "Pixel 7" ? ["camera"] : [], deviceScaleFactor: 2, reducedMotion: "reduce" });
  const page = async () => {
    const p = await context.newPage();
    watch(p, [new URL(site).host, new URL(relay).host, new URL(shows).host]);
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
/** The owner chooses another password. Wherever they were signed in, they have to do it again. */
const chooses = async (words) => {
  const { stdout } = spawnSync(program("trine"), ["setup-code"], { env: { ...env, TRINE_DATA_DIR: join(folder, "box/state") }, encoding: "utf8" });
  const done = await send("", { op: "set_up", code: stdout.split("\n")[0], password: words });
  assert.equal(done.reply, "token", JSON.stringify(done));
  [password, ownerToken] = [words, done.token];
};
/** As from a chat or an icon: not a page that was open already. */
const afresh = async (p, address) => {
  await p.goto("about:blank");
  await p.goto(address);
};
const open = async (p) => {
  await heading("Welcome back", p);
  await button("Open Trine", p).click();
};

/** Fits, reads well and works with a screen reader: narrow or wide, light or dark, and with large text. */
const wide = [
  [1280, 800],
  [820, 1180],
  [844, 390],
];
async function looks(p, name, sizes = [[390, 844], [320, 844]]) {
  const before = p.viewportSize();
  const tooWide = (width) =>
    p.evaluate((width) => {
      const cut = [...document.querySelectorAll("button, h1, h2, label, p")].filter((e) => e.clientWidth && e.scrollWidth > e.clientWidth + 1);
      return [document.documentElement.scrollWidth > width && "the page", ...cut.map((e) => e.textContent.slice(0, 40))].filter(Boolean);
    }, width);
  for (const [width, height] of sizes)
    for (const colorScheme of ["light", "dark"]) {
      await p.setViewportSize({ width, height });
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

const manifest = (name, title, signIn) => `
name = "${name}"
title = "${title}"
about = "For these checks."
memory = "128M"
disk = "1G"
[web]
port = 8080
[sign_in]
${signIn}
[services.app]
image = "docker.io/example/${name}:1.0"
data = ["/data"]
[services.app.env]
ISSUER = "{{sign_in.url}}"
`;

try {
  await start("examples/relay", [`127.0.0.1:${relayPort}`], "http://");
  const pages = join(import.meta.dirname, "dist");
  // `trine dev` takes the catalog from the folder it is started in.
  symlinkSync(join(import.meta.dirname, "../apps"), join(folder, "apps"));
  const at = ["--port", String(PORT), "--dir", join(folder, "box"), "--pages", pages, "--relay", relay, "--phone-page", site, "--phone-window", shows];
  const said = await start("trine", ["dev", "--demo", ...at], "The demo is ready.");
  password = /Password +(\S+)/.exec(said)[1];
  agentToken = /TRINE_TOKEN=(\S+)/.exec(said)[1];
  ownerToken = (await send("", { op: "sign_in", password })).token;
  const fake = ["--use-fake-ui-for-media-stream", "--use-fake-device-for-media-stream", "--use-file-for-fake-video-capture=" + camera];
  browser = await chromium.launch({ args: fake });
  await flows();
  await aNewServer();
  assert.deepEqual([...errors, ...wrong], []);
  console.log("All passed.");
} finally {
  await browser?.close();
  for (const server of [website, windowSite, ...apps]) server.close();
  for (const child of running) {
    child.removeAllListeners("exit");
    child.kill();
  }
  rmSync(folder, { recursive: true });
}

/** Has the owner do this, and waits until it is done. */
async function does(action) {
  let change = await asOwner({ op: "propose", action, reason: "A test." });
  if (change.state === "waiting") {
    const { digest, confirm_text } = change.preview.review;
    change = await asOwner({ op: "approve", id: change.id, digest, confirm_text });
  }
  while (change.state === "running") {
    await new Promise((go) => setTimeout(go, 200));
    change = await asOwner({ op: "change", id: change.id });
  }
  assert.equal(change.state, "done", JSON.stringify(change));
}
/**
 * What the pretend machine shows for an app is one page. This one takes its place, and does what real apps
 * do: it sends people to Pocket ID, keeps them signed in with a cookie, wants to be in no frame, runs only
 * the scripts it knows, and talks over a WebSocket.
 */
function reader() {
  const [own, people] = ["reader", "pocket-id"].map((app) => `${app}.localhost:${PORT}`);
  const [names, live, files] = [new Map(), new Set(), []];
  const proof = "a".repeat(43);
  const page = (name) => `<!doctype html><html lang="en"><title>Reader</title><meta name="viewport" content="width=device-width">
    <link rel="stylesheet" href="/solid.css"><link rel="stylesheet" href="/look.css"><img src="/dot.svg" alt=""><img src="/dot.svg" alt="">
    <h1>Hello, ${name}</h1><p id="cookies"></p><p id="left"></p><p id="trine"></p><p id="said"></p>
    <a href="http://${own}/more">More</a> <a href="http://localhost:${windowPort}/" target="_blank">Elsewhere</a>
    <script nonce="abc">
      const show = (id, text) => (document.getElementById(id).textContent = text);
      document.cookie = "theme=dark; path=/";
      show("cookies", document.cookie);
      show("left", localStorage.length + " things were left");
      localStorage.setItem("mark", "1");
      try { show("trine", "Trine is open: " + top.localStorage.length); } catch { show("trine", "Trine is closed"); }
      const socket = new WebSocket("ws://" + location.host + "/live");
      socket.onopen = () => socket.send("é".repeat(40000));
      socket.onmessage = async ({ data }) => show("said", "It said " + data.length + data[0]);
      socket.onclose = () => show("said", "It hung up");
    </script></html>`;
  const redeem = (code) =>
    new Promise((go, fail) => {
      const headers = { Host: people, "Content-Type": "application/x-www-form-urlencoded" };
      const asks = ask({ host: "127.0.0.1", port: PORT, path: "/api/oidc/token", method: "POST", headers }, async (reply) => {
        const { id_token } = JSON.parse(Buffer.concat(await reply.toArray()));
        go(JSON.parse(Buffer.from(id_token.split(".")[1], "base64url")).name);
      });
      const what = { grant_type: "authorization_code", client_id: "reader", code, redirect_uri: `http://${own}/callback`, code_verifier: proof };
      asks.on("error", fail).end(String(new URLSearchParams(what)));
    });
  const server = createServer(async (request, answer) => {
    const { pathname, searchParams } = new URL(request.url, "http://" + own);
    const cookies = request.headers.cookie ?? "";
    const name = names.get(/session=(\w+)/.exec(cookies)?.[1]);
    if (pathname === "/callback") {
      const session = String(names.size + 1);
      names.set(session, await redeem(searchParams.get("code")));
      return answer.writeHead(302, { Location: "/", "Set-Cookie": `session=${session}; Path=/; HttpOnly` }).end();
    }
    if (!name) {
      const challenge = createHash("sha256").update(proof).digest("base64url");
      const what = { client_id: "reader", response_type: "code", scope: "openid", redirect_uri: `http://${own}/callback`, state: "s", code_challenge: challenge, code_challenge_method: "S256" };
      return answer.writeHead(302, { Location: `http://${people}/authorize?${new URLSearchParams(what)}` }).end();
    }
    const headers = { "Content-Type": "text/html; charset=utf-8", "X-Frame-Options": "DENY", "Content-Security-Policy": "script-src 'nonce-abc'; frame-ancestors 'none'" };
    if (pathname === "/") return answer.writeHead(200, headers).end(page(name));
    const lasts = { "/solid.css": "public, max-age=86400, immutable", "/look.css": "max-age=0", "/dot.svg": "private, max-age=86400" }[pathname];
    if (lasts) {
      const same = request.headers["if-none-match"] === '"1"';
      files.push(pathname + (same ? " is the same" : ""));
      const type = pathname.endsWith("css") ? "text/css" : "image/svg+xml";
      answer.writeHead(same ? 304 : 200, { "Content-Type": type, "Cache-Control": lasts, ETag: '"1"' });
      return answer.end(same ? "" : pathname === "/dot.svg" ? '<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"/>' : "h1 { letter-spacing: 3px }");
    }
    answer.writeHead(200, headers).end(`<!doctype html><html lang="en"><title>More</title><h1>More for ${name}</h1><p>${cookies.includes("theme=dark") ? "In the dark" : "In the light"}</p></html>`);
  });
  // It says back what it hears.
  server.on("upgrade", (request, socket) => {
    const accept = createHash("sha1").update(request.headers["sec-websocket-key"] + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11").digest("base64");
    socket.write(`HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Accept: ${accept}\r\n\r\n`);
    live.add(socket);
    for (const end of ["end", "close", "error"]) socket.on(end, () => live.delete(socket) && socket.destroy());
    let had = Buffer.alloc(0);
    socket.on("data", (part) => {
      had = Buffer.concat([had, part]);
      // One long message: 127, eight bytes for its length, and four for the mask, which is all zeros here.
      const size = had.length > 14 ? Number(had.readBigUInt64BE(2)) : Infinity;
      if (had.length < 14 + size) return;
      socket.write(Buffer.concat([Buffer.from([0x81]), Buffer.from([127]), had.subarray(2, 10), had.subarray(14, 14 + size)]));
      had = had.subarray(14 + size);
    });
  });
  const at = join(folder, "box/run/web/reader.sock");
  rmSync(at, { force: true });
  server.listen(at);
  apps.push(server);
  return [live, files];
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
  let link, typed9;
  await step("the dashboard shows a picture for the owner's phone, and the same as a link", async () => {
    await desk.goto(box + "/agents");
    await desk.getByLabel("Password").fill(password);
    await button("Sign in", desk).click();
    await button("Connect a device", desk).click();
    const shown = desk.getByRole("region", { name: "Only shown now" });
    typed9 = await shown.locator(".command pre").first().textContent();
    link = await shown.locator(".command pre").nth(1).textContent();
    assert.match(typed9, /^[B-Z]{3}-[B-Z]{3}-[B-Z]{3}$/);
    assert(link.startsWith(site + "#pair="), link);
    await shown.getByText("It works once, for ten minutes.").waitFor();
    // Nothing may lie over it, wherever the page is scrolled to.
    const image = shown.getByRole("img", { name: "Code that connects your device" });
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

  await step("a computer connects with the code alone, and has the whole dashboard", async () => {
    const other = await phone({ device: "Desktop Chrome" });
    const p = other.first;
    await p.goto(site + "#/changes/1");
    await heading("This device isn’t connected yet", p);
    await afresh(p, site);
    await heading("Connect to your server", p);
    await button("Scan the picture instead", p).waitFor();
    await looks(p, "computer", wide);
    await p.getByLabel("Your server’s code").fill((await pairs("laptop"))[0]);
    await button("Find my server", p).click();
    await heading("Connect this device to your server", p);
    await looks(p, "computer-connect", wide);
    await button("Connect", p).click();
    // Nobody asks for a password.
    await p.getByRole("link", { name: "Agents" }).first().click();
    await p.getByText("The device you’re on.").waitFor();
    await looks(p, "computer-agents", wide);
    await does({ do: "shut_out", name: "laptop" });
    await heading("This device was disconnected", p);
    await other.context.close();
  });
  await step("a browser that can't lock it says so before the code is used", async () => {
    for (const sensor of [null, { hasPrf: false }]) {
      const other = await phone({ sensor });
      await other.first.goto(link);
      if (sensor) await button("Connect", other.first).click();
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
    await heading("Connect this device to your server", other.first);
    assert(!other.first.url().includes("pair"));
    // A link in a chat opens the browser, which doesn't know what the icon knows.
    const p = await other.page();
    await p.goto(site + "#/changes/17");
    await heading("This device isn’t connected yet", p);
    await p.getByText("Is Trine on your home screen? Then open it from there.").waitFor();
    await looks(p, "not-connected");
    await other.context.close();
  });

  await step("a code that is typed leads to the same as the picture, and a wrong one to nobody", async () => {
    const other = await phone();
    await other.first.goto(site);
    const field = other.first.getByLabel("Or type the code");
    await field.fill("KWM-TRQ-XP7");
    await button("Find my server", other.first).click();
    await other.first.getByRole("alert").getByText("A code has nine letters and no digits").waitFor();
    await field.fill((typed9[0] === "B" ? "C" : "B") + typed9.slice(1));
    await button("Find my server", other.first).click();
    await button("Looking for your server…", other.first).waitFor();
    await other.first.getByRole("alert").getByText("No server has this code.").waitFor();
    await field.fill(typed9.toLowerCase().replaceAll("-", " "));
    await looks(other.first, "typed");
    const began = Date.now();
    await field.press("Enter");
    await heading("Connect this device to your server", other.first);
    console.log(`     found in ${((Date.now() - began) / 1000).toFixed(1)} s`);
    await other.context.close();
  });

  await step("the camera reads the code, and connecting takes the owner's finger", async () => {
    const image = desk.getByRole("img", { name: "Code that connects your device" });
    const cells = await image.evaluate((svg) => [svg.viewBox.baseVal.width, svg.querySelector("path").getAttribute("d")]);
    const rows = Array.from({ length: cells[0] }, () => Array(cells[0]).fill("0"));
    for (const [, x, y] of cells[1].matchAll(/M(\d+) (\d+)h/g)) rows[y][x] = "1";
    writeFileSync(camera, film(rows));
    await pixel.goto(site);
    await heading("Connect to your server", pixel);
    await looks(pixel, "scan");
    await button("Scan the picture", pixel).click();
    await heading("Connect this device to your server", pixel);
    await looks(pixel, "connect");
    await pixel.stranger();
    await button("Connect", pixel).click();
    await pixel.getByRole("alert").getByText("That didn’t work. Try once more.").waitFor();
    assert(!(await kept(pixel)).includes("sealed"));
    await pixel.newSensor();
    await button("Connect", pixel).click();
    await heading(/One thing needs a look/, pixel);
    await button("Disconnect your device", desk).waitFor();
    await button("Done", desk).click();
  });
  await step("the code works once", async () => {
    const other = await phone();
    await other.first.goto(site);
    await other.first.getByLabel("Or type the code").fill(link);
    await button("Connect", other.first).click();
    await other.first.getByRole("alert").getByText("That code was used already").waitFor();
    assert(!(await kept(other.first)).includes("sealed"));
    await looks(other.first, "used-code");
    await button("Use another code", other.first).click();
    await heading("Connect to your server", other.first);
    await other.context.close();
  });
  await step("what the phone keeps can't be read, and opens with a finger", async () => {
    const { "trine-lock": text, ...rest } = JSON.parse(await kept(pixel));
    assert.deepEqual(Object.keys(JSON.parse(text)).sort(), ["credential", "own", "passkey", "salt", "sealed"]);
    assert(!JSON.stringify(rest).includes(server) && !text.includes(server) && !text.includes("signedIn"));
    // Loading the page again loses nothing, although the code is used up.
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
    await button("Approve", p).click();
    await p.getByText("Nothing was approved. The change still waits for you.").waitFor();
    await looks(p, "change-kept");
    assert.equal(await state(change.id), "waiting");
    await button("Approve", p).click();
    await p.locator(".hero .state.done").waitFor();
    await p.getByText("The owner approved the reviewed change on their device, with their fingerprint, face or screen lock.").waitFor();
    assert(await p.getByRole("region", { name: "Only shown now" }).locator("pre").textContent());
    await looks(p, "approved");
    const after = await asAgent({ op: "change", id: change.id });
    assert.equal(after.state, "done");
    assert(!after.told);
    await desk.goto(box + "/changes/" + change.id);
    await desk.getByText("The owner approved the reviewed change on their device").waitFor();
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
    await button("Approve", pixel).click();
    const shown = pixel.getByRole("region", { name: "Only shown now" });
    assert(await shown.locator("pre").textContent());
    await button("Done", pixel).click();
    await pixel.evaluate(() => (location.hash = "/activity"));
    await pixel.getByText("You on your device").first().waitFor();
    // A small thing goes ahead at once.
    await pixel.evaluate(() => (location.hash = "/apps/forgejo"));
    await button("Restart Forgejo", pixel).click();
    await button("Restart", pixel.getByRole("dialog")).click();
    await pixel.getByRole("status").getByText("Restarted Forgejo.").waitFor({ timeout: 25000 });
  });
  await step("a chat connects with two taps: its app, and send", async () => {
    // No chat's own website is asked for anything. The browser caches nothing while this is on.
    const claude = "https://claude.ai/**";
    await pixel.context().route(claude, (route) => route.fulfill({ contentType: "text/html", body: "<title>A chat</title>" }));
    await pixel.evaluate(() => (location.hash = "/"));
    for (const app of ["Claude", "ChatGPT", "Grok"]) await button(app, pixel).waitFor();
    await looks(pixel, "chats");
    const [chat] = await Promise.all([pixel.context().waitForEvent("page"), button("Claude", pixel).click()]);
    await chat.waitForURL("https://claude.ai/new?q=*");
    const message = new URL(chat.url()).searchParams.get("q");
    assert.match(message, /home server/);
    assert(await chat.evaluate(() => !opener && !document.referrer));
    await chat.close();
    await pixel.context().unroute(claude);
    // What the chat then does.
    const code = / join (\w{24})\w{64}@/.exec(message)[1];
    await pixel.getByText(/^Send the message in Claude\./).waitFor();
    // From now on they are links, which every browser opens.
    await pixel.getByRole("link", { name: "ChatGPT", exact: true }).waitFor();
    await looks(pixel, "chat-sent");
    const joined = await new Promise((answer, fail) => {
      const line = connect(join(folder, "box/run/engine.sock"), () => line.write(JSON.stringify({ token: "", agent: "claude", request: { op: "join", code, name: "claude" } }) + "\n"));
      line.on("data", (part) => line.end(() => answer(JSON.parse(part)))).on("error", fail);
    });
    assert.equal(joined.name, "claude", JSON.stringify(joined));
    await pixel.getByText("Claude is connected. Ask it anything about your server.").waitFor();
    await looks(pixel, "chat-connected");
    await does({ do: "shut_out", name: "claude" });
  });
  await step("with another password the phone is still connected, and asks for it once", async () => {
    await chooses("one that only I know");
    await heading("Sign in", pixel);
    await looks(pixel, "sign-in");
    await pixel.getByLabel("Your Trine password").fill("wrong");
    await button("Sign in", pixel).click();
    await pixel.getByRole("alert").getByText("That isn't the password").waitFor();
    await signIn(pixel);
    await pixel.locator(".shell main h1").waitFor();
    await afresh(pixel, site);
    await open(pixel);
    await pixel.locator(".shell main h1").waitFor();
    await desk.goto(box);
    await desk.getByLabel("Password").fill(password);
    await button("Sign in", desk).click();
    await desk.locator(".shell main h1").waitFor();
  });
  await step("forgetting the server takes the device off its list", async () => {
    const other = await phone();
    const p = other.first;
    await p.goto((await pairs("tablet"))[1]);
    await button("Connect", p).click();
    await p.locator(".connection").click();
    await button("Forget this server", p).click();
    await heading("Forget this server?", p);
    await button("Keep it", p).click();
    await p.locator(".shell main h1").waitFor();
    await p.locator(".connection").click();
    await looks(p, "server-menu");
    await button("Forget this server", p).click();
    await button("Forget it", p).click();
    await heading("Connect to your server", p);
    assert(!(await kept(p)).includes("trine-lock"));
    assert(!typed("agents").places.some(({ name }) => name === "tablet"));
    await other.context.close();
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

  const live = await opens(pixel, desk);

  const second = await phone();
  const { version } = JSON.parse(readFileSync(join(import.meta.dirname, "package.json"), "utf8"));
  await step("a phone that isn't connected gets to the change after it is", async () => {
    // With an authenticator too, it takes a code of that to make the phone's code. Then it isn't asked for there.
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
    await heading("This device isn’t connected yet", p);
    // Its camera opens a page of its own. The passkey is made there.
    const tab = await second.page();
    await tab.goto((await pairs("tablet", enabled.recovery[0]))[1]);
    await button("Connect", tab).click();
    await heading(change.title + "?", tab);
    // After a new password they need both, once.
    await chooses("another that only I know");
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
    await button("Approve", tab).click();
    await tab.locator(".hero .state.done").waitFor();
    await tab.getByText(`Your server has Trine ${version}, and this page is made for 99.0.0.`).waitFor();
    await asOwner({ op: "owner_factor", mode: "disable", password, code: enabled.recovery[2] });
    await p.close();
    second.first = tab;
  });
  await step("the owner can disconnect the phone they are on", async () => {
    const p = second.first;
    await p.evaluate(() => (location.hash = "/agents"));
    await p.getByText("The device you’re on.").waitFor();
    await looks(p, "agents");
    // The next device gets its code here as well, for a finger.
    await button("Connect another device", p).click();
    await button("Approve", p).click();
    const shown = p.getByRole("region", { name: "Only shown now" });
    await shown.getByRole("img", { name: "Code that connects your device" }).waitFor();
    await shown.getByText("gets in as you, so give it to nobody else").waitFor();
    await looks(p, "next-device");
    await p.evaluate(() => (location.hash = "/agents"));
    await button("Disconnect your tablet", p).click();
    await button("Disconnect", p.getByRole("dialog")).click();
    await button("Approve", p).click();
    await heading("This device was disconnected", p);
    assert(!(await kept(p)).includes("sealed"));
    await second.context.close();
  });
  await step("disconnecting the phone from the dashboard ends it", async () => {
    const change = await asks();
    await pixel.goto(change.phone_link);
    await heading("Sign in", pixel);
    await signIn(pixel);
    // Someone else has the phone in their hand, open.
    await button("Approve", pixel).waitFor();
    await pixel.stranger();
    await button("Approve", pixel).click();
    await pixel.getByText("Nothing was approved. The change still waits for you.").waitFor();
    assert.equal(await state(change.id), "waiting");
    await pixel.evaluate(() => (location.hash = "/open/reader"));
    await pixel.frameLocator("iframe[title=Reader]").getByText("It said 40000é").waitFor();
    assert.equal(live.size, 1);
    await desk.goto(box + "/agents");
    await desk.getByLabel("Password", { exact: true }).fill(password);
    await button("Sign in", desk).click();
    await button("Disconnect your device", desk).click();
    await button("Disconnect", desk.getByRole("dialog")).click();
    await heading("This device was disconnected", pixel);
    assert.deepEqual([await pixel.locator("iframe:not([hidden])").count(), live.size], [0, 0]);
    await looks(pixel, "shut-out");
    assert(!(await kept(pixel)).includes("sealed"));
    assert.deepEqual(await pixel.evaluate(async () => (await caches.keys()).filter((name) => !name.startsWith("trine-"))), []);
    await afresh(pixel, site);
    await heading("Connect to your server", pixel);
  });
  await context.close();
}
/** Apps inside Trine's page. */
async function opens(p, desk) {
  const go = (to) => p.evaluate((to) => (location.hash = to), to);
  const says = (title) => p.getByRole("alert").getByRole("heading", { name: title }).waitFor();
  const frame = (title, page = p) => page.frameLocator(`iframe[title="${title}"]`);
  let [live, files] = [];
  await step("an app opens inside Trine, and whoever has the phone is signed in to it", async () => {
    await does({ do: "apply", file: manifest("reader", "Reader", 'callbacks = ["/callback"]') });
    await does({ do: "apply", file: manifest("attic", "Attic", 'callbacks = ["/callback"]\nwho = ["viewer"]') });
    [live, files] = reader();
    await open(p);
    await go("/apps/reader");
    await p.getByRole("link", { name: "Open Reader" }).click();
    // Pocket ID has nobody yet.
    await says("Nobody is signed in to Reader");
    await looks(p, "open-nobody");
    await does({ do: "invite", person: "maya", title: "Maya" });
    await go("/");
    await p.getByRole("link", { name: "Open Reader" }).click();
    const app = frame("Reader");
    await app.getByRole("heading", { name: "Hello, Maya" }).waitFor();
    await app.getByText("theme=dark", { exact: true }).waitFor();
    await app.getByText("Trine is closed").waitFor();
    await app.getByText("It said 40000é").waitFor();
    assert.equal(live.size, 1);
    // Some apps, such as Actual, run only in such a page.
    assert(await app.locator("body").evaluate(() => crossOriginIsolated));
    await looks(p, "open");
    // Another website opens in the browser.
    const [other] = await Promise.all([p.context().waitForEvent("page"), app.getByRole("link", { name: "Elsewhere" }).click()]);
    await heading("There’s nothing here by itself", other);
    await other.close();
    // Its own address is the server's, which the phone can't reach.
    await app.getByRole("link", { name: "More" }).click();
    await app.getByRole("heading", { name: "More for Maya" }).waitFor();
    await app.getByText("In the dark").waitFor();
  });
  await step("the next app finds nothing of the last one, and the server still knows who is signed in", async () => {
    await p.getByRole("link", { name: "Trine", exact: true }).click();
    await p.locator(".shell main h1").waitFor();
    assert.equal(await p.locator("iframe:not([hidden])").count(), 0);
    await go("/open/forgejo");
    await frame("Forgejo").getByText("This page stands in for Forgejo.").waitFor();
    assert.deepEqual(await frame("Forgejo").locator("body").evaluate(() => Object.keys(localStorage)), []);
    await go("/open/reader");
    await frame("Reader").getByText("0 things were left").waitFor();
    await button("Load Reader again", p).click();
    await frame("Reader").getByText("0 things were left").waitFor();
  });
  await step("an app's programs stay on the phone for the next time, and its pictures don't", async () => {
    // It was opened three times by now. What Trine keeps is never run at its own address.
    assert.deepEqual(files.splice(0).sort(), ["/dot.svg", "/dot.svg", "/dot.svg", "/look.css", "/look.css is the same", "/look.css is the same", "/solid.css"]);
    assert.equal(await frame("Reader").locator("h1").evaluate((h) => getComputedStyle(h).letterSpacing), "3px");
    const kept = () => p.evaluate(async () => (await (await caches.open("programs")).keys()).map((one) => one.url));
    assert.deepEqual((await kept()).sort(), ["https://reader.invalid/look.css", "https://reader.invalid/solid.css"]);
    await go("/");
    await p.waitForFunction(async () => !(await caches.has("open")));
  });
  await step("an app that is for others, or isn't running, says so in its place", async () => {
    await go("/open/attic");
    await says("You can’t open Attic");
    await looks(p, "open-refused");
    await does({ do: "stop", app: "forgejo" });
    await go("/open/forgejo");
    await says("Forgejo isn’t running");
    await looks(p, "open-stopped");
    await does({ do: "start", app: "forgejo" });
  });
  await step("a server that is off, and another tab with an app, are no riddle", async () => {
    const trine = running.at(-1);
    trine.kill("SIGSTOP");
    await go("/open/reader");
    await says("Your server isn’t answering");
    await looks(p, "open-away");
    trine.kill("SIGCONT");
    await button("Try again", p).click();
    await frame("Reader").getByRole("heading", { name: "Hello, Maya" }).waitFor();
    await go("/");
    const tab = await p.context().newPage();
    await tab.goto(site + "sw.js");
    await tab.evaluate(() => void navigator.locks.request("trine-window", () => new Promise(() => {})));
    await go("/open/reader");
    await says("Another tab shows an app");
    await looks(p, "open-elsewhere");
    await tab.close();
    await button("Try again", p).click();
    await frame("Reader").getByRole("heading", { name: "Hello, Maya" }).waitFor();
  });
  await step("a link that opens only on the server isn't shown on a connected device, which says what comes first", async () => {
    const asked = await asAgent({ op: "propose", action: { do: "invite", person: "ada", title: "Ada" }, reason: "You asked for it." });
    await go("/changes/" + asked.id);
    await p.getByText("trine address NAME.duckdns.org").waitFor();
    await button("Open it to everyone at home", p).waitFor();
    await looks(p, "invite");
    await button("Approve", p).click();
    await p.getByRole("heading", { name: "Ada is in, but the link doesn’t open on other devices yet" }).waitFor();
    await looks(p, "invited");
    assert(!(await p.content()).includes("/lc/"));
    await go("/people");
    await p.getByRole("heading", { name: "Links don’t open on other devices yet" }).waitFor();
    assert.equal(await p.getByRole("button", { name: /link/ }).count(), 0);
    // Their device can still be connected.
    await p.getByLabel("Their name").fill("Bo");
    await button("Add", p).click();
    await button("Approve", p).click();
    await p.getByRole("link", { name: "People" }).first().click();
    await button("Connect a device for Bo", p).waitFor();
    await looks(p, "people");
    assert(!(await p.content()).includes("/lc/"));
    for (const person of ["ada", "bo"]) await does({ do: "remove_person", person });
    await go("/");
  });
  await step("someone else's phone has their apps and nothing of the server, for as long as they are here", async () => {
    await does({ do: "invite", person: "kim", title: "Kim" });
    await desk.goto(box + "/people");
    await button("Connect a device for Kim", desk).click();
    await desk.getByRole("heading", { name: "Connect their phone, tablet or computer" }).waitFor();
    const link = await desk.getByRole("region", { name: "Only shown now" }).locator(".command pre").nth(1).textContent();
    const { context, first: theirs } = await phone();
    await theirs.goto(link);
    await button("Connect", theirs).click();
    // Nobody asks for the owner's password.
    await heading("Hello, Kim", theirs);
    assert.equal(await theirs.getByRole("link", { name: "Reader", exact: true }).count(), 1);
    assert.equal(await theirs.getByRole("link").count(), 1);
    await looks(theirs, "family");
    await theirs.evaluate(() => (location.hash = "/agents"));
    await heading("Hello, Kim", theirs);
    await theirs.reload();
    await open(theirs);
    await theirs.getByRole("link", { name: "Reader" }).click();
    await frame("Reader", theirs).getByRole("heading", { name: "Hello, Kim" }).waitFor();
    await theirs.evaluate(() => (location.hash = "/open/forgejo"));
    await theirs.getByRole("alert").getByRole("heading", { name: "You can’t open forgejo" }).waitFor();
    await looks(theirs, "family-refused");
    await desk.goto(box + "/agents");
    await desk.getByText("Kim’s device").waitFor();
    await desk.getByText(/^For their apps\./).waitFor();
    // An agent can do the same, and only the owner gets to see the picture.
    assert.equal(typed("people").phones, true);
    assert.deepEqual(typed("agents").places.flatMap(({ person }) => person ?? []), ["kim"]);
    const asked = typed("pair", "tablet", "--phone", "--person", "kim", "--why", "For the train.");
    assert.equal(asked.state, "waiting", JSON.stringify(asked));
    assert.equal((await asOwner({ op: "approve", id: asked.id, digest: asked.preview.review.digest })).state, "done");
    assert.doesNotMatch(JSON.stringify(typed("change", asked.id)), /#pair=/);
    await does({ do: "remove_person", person: "kim" });
    await heading("This device was disconnected", theirs);
    await context.close();
  });
  await step("whoever is taken out of the people here loses what is open", async () => {
    await go("/open/reader");
    await frame("Reader").getByText("It said 40000é").waitFor();
    // There is always an admin. The phone of the owner is the first one's.
    await does({ do: "invite", person: "sam", title: "Sam", role: "admin" });
    await does({ do: "remove_person", person: "maya" });
    await frame("Reader").getByText("It hung up").waitFor();
    assert.equal(live.size, 0);
    await button("Load Reader again", p).click();
    await frame("Reader").getByRole("heading", { name: "Hello, Sam" }).waitFor();
    await go("/");
    await p.locator(".shell main h1").waitFor();
  });
  return live;
}
/** A server that somebody tries out: the command says what connects the first device. */
async function aNewServer() {
  const dir = join(folder, "new");
  await start("trine", ["dev", "--new", "--port", String(PORT + 1), "--dir", dir, "--pages", join(import.meta.dirname, "dist"), "--relay", relay, "--phone-page", site], "trine set-up --try");
  const server = running.at(-1);
  const trine = (...words) => spawnSync(program("trine"), words, { env: { ...env, HOME: folder, TRINE_SOCKET: join(dir, "run/engine.sock") }, encoding: "utf8" });
  let { context, first: p } = await phone();
  await step("on a new server the first device needs the code and no password", async () => {
    const connects = async () => {
      const said = trine("set-up", "--try");
      assert.equal(said.status, 0, said.stderr);
      const [typed] = /\b[B-Z]{3}-[B-Z]{3}-[B-Z]{3}\b/.exec(said.stdout);
      await p.goto(site);
      await p.getByLabel("Or type the code").fill(typed);
      await button("Find my server", p).click();
      await button("Connect", p).click();
      await p.locator(".shell main h1").waitFor();
    };
    await connects();
    await looks(p, "new-home");
    // Whoever lost that device gets in with a new code, which puts the lost one out.
    const other = await phone();
    const lost = p;
    p = other.first;
    await connects();
    await heading("This device was disconnected", lost);
    await context.close();
    context = other.context;
  });
  await step("a device can forget a server that is gone", async () => {
    server.kill("SIGSTOP");
    await p.reload();
    await open(p);
    // It is looked for where it was last and then everywhere.
    await p.getByRole("heading", { name: "Your server isn’t answering" }).waitFor({ timeout: 40000 });
    await looks(p, "server-gone");
    await button("Forget this server", p).click();
    await button("Forget it", p).click();
    await heading("Connect to your server", p);
    assert(!(await kept(p)).includes("trine-lock"));
    server.kill("SIGCONT");
    await context.close();
  });
}
/** What connects a device: the letters to type and the link. With an authenticator, it waits for a code of that. */
async function pairs(name, ownerCode) {
  let change = await asOwner({ op: "propose", action: { do: "pair", name, phone: true }, reason: "A test." });
  assert.equal(change.state, ownerCode ? "waiting" : "done");
  if (ownerCode) change = await asOwner({ op: "approve", id: change.id, digest: change.preview.review.digest, owner_code: ownerCode });
  return change.told.steps.map((step) => step.copy);
}
