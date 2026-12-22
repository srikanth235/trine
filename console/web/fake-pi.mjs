// A stand-in for the Pi, so the console can run without one. It keeps everything in memory.
//   pnpm pi    serves the built console on http://127.0.0.1:4176
//   pnpm dev   the same, with live reload
// Sign in with the key it prints. Mailbox password: "mail".
// POST /fake {"scenario":"well|trouble|empty"} resets it. {"down":true} makes it stop answering.
import { randomBytes } from "node:crypto";
import { readFileSync } from "node:fs";
import http from "node:http";
import { fileURLToPath } from "node:url";

const PORT = Number(process.env.PORT ?? 4176);
const HOST = "127.0.0.1:" + PORT;
export const ORIGIN = "http://" + HOST;
export const KEY = "0".repeat(63) + "1";
const token = () => randomBytes(32).toString("hex");
const now = () => Math.floor(Date.now() / 1000);
const MIB = 1048576;
const hash = (seed) => [...Array(64)].map((_, i) => ((seed * 31 + i * i * 7 + i * seed) % 16).toString(16)).join("");
const names = { zola: "Zola", forgejo: "Forgejo", stalwart: "Stalwart", miniflux: "Miniflux", opencode: "OpenCode" };

const release = (profile, version, seed, packaged, guest_mib, limit_mib, disk_mib) => ({
  id: 1, name: names[profile], profile, version, packaged, image_sha256: hash(seed), worker_sha256: hash(seed + 90),
  guest_mib, limit_mib, disk_mib, weight: 100, archived: false, autostart: true, restart: true, backup: true,
});
const catalog = [
  release("zola", "0.23.6", 1, true, 128, 192, 16),
  release("forgejo", "17.0.4+trine.3", 2, true, 384, 512, 1024),
  release("forgejo", "17.0.5+trine.1", 3, true, 384, 512, 1024),
  release("stalwart", "1.3.2+trine.3", 4, true, 512, 704, 768),
  release("miniflux", "2.3.6+pg17.12", 5, true, 320, 512, 1024),
  release("opencode", "2.6.6", 6, true, 640, 896, 2048),
];
class Refused extends Error {
  constructor(status, message) {
    super(message);
    this.status = status;
  }
}
const need = (ok, message, status = 400) => {
  if (!ok) throw new Refused(status, message);
};

function world(scenario = "well", speed = 1200) {
  const t = now();
  const vm = (id, name, policy, pss, extra = {}) => ({
    id, name, policy: policy && { ...policy, id, name }, state: "active", result: "success", healthy: true, paused: false, undo: false,
    restarts: 0, pid: 1000 + id * 111, pss: pss * 1024, peak: Math.round(pss * 1.4), ...extra,
  });
  const by = (version) => catalog.find((r) => r.version === version);
  const old = { ...by("0.23.6"), packaged: false, image_sha256: hash(44) };
  const w = {
    speed,
    down: false,
    working: false,
    task: null,
    backup: { phase: "complete", last: t - 5 * 3600, bytes: 14.2 * MIB, sets: 3, started: t - 5 * 3600 - 90 },
    network: null,
    events: [
      { vm: null, action: "backup", result: "ok", at: t - 5 * 3600 },
      { vm: 5, action: "restart", result: "ok", at: t - 9 * 3600 },
      { vm: 6, action: "environment", result: "ok", at: t - 30 * 3600 },
    ],
    vms: [
      vm(1, "Whitefield blog", old, 96),
      vm(2, "Preview", old, 94),
      vm(3, "Git", by("17.0.4+trine.3"), 318),
      vm(4, "Local mail", by("1.3.2+trine.3"), 402),
      vm(5, "Miniflux", by("2.3.6+pg17.12"), 296, { restarts: 1 }),
      vm(6, "OpenCode", by("2.6.6"), 598),
    ],
    env: { 3: {}, 4: {}, 5: { POLLING_FREQUENCY: "30" }, 6: { ANTHROPIC_BASE_URL: "x" } },
    settings: { revision: 4, files: {}, secrets: { "model-key": { value: "x", grants: { 6: "ANTHROPIC_API_KEY" } } } },
    snapshots: [5, 29, 53].map((h, i) => ({ id: hash(20 + i), time: new Date((t - h * 3600) * 1000).toISOString(), apps: [1, 2, 3, 4, 5, 6], controller: true })),
    mail: [
      { id: "m1", subject: "Welcome to Local mail", from: "owner@trine.home.arpa", to: "notes@trine.home.arpa", body: "This stays on the Pi.\n\nNothing leaves your network.", at: new Date((t - 86400) * 1000).toISOString(), truncated: false },
      { id: "m2", subject: "Shopping", from: "notes@trine.home.arpa", to: "owner@trine.home.arpa", body: "Coffee, filters, SD card.", at: new Date((t - 7200) * 1000).toISOString(), truncated: true },
    ],
  };
  if (scenario === "trouble") {
    Object.assign(w.vms[4], { state: "failed", result: "oom-kill", healthy: false, pid: null, pss: null, restarts: 4 });
    Object.assign(w.vms[1], { state: "inactive", healthy: false, paused: true, pid: null, pss: null });
    Object.assign(w.vms[5], { healthy: false });
    w.vms.push(vm(7, "Old notes", { ...by("0.23.6"), archived: true, autostart: false, restart: false }, 0, { state: "inactive", healthy: false, pid: null, pss: null }));
    w.vms.push(vm(8, "Scratch", null, 0, { state: "inactive", healthy: false, pid: null, pss: null, restarts: null }));
    w.backup = { phase: "failed", started: t - 5 * 3600, last: t - 29 * 3600, slot: 5, count: 4, total: 6, bytes: 9 * MIB, sets: 2 };
    w.task = { phase: "failed", kind: "update", id: 3, message: "The new release didn’t start. The previous release is running again.", at: t - 900 };
    w.events.unshift({ vm: 3, action: "update", result: "error", at: t - 900 }, { vm: 5, action: "backup", result: "error", at: t - 5 * 3600 });
    w.network = { enabled: true, forward: "authenticated", reverse: "denied", generation: 2, tested: t - 7200 };
    w.vms[2].undo = true;
  }
  if (scenario === "empty") Object.assign(w, { snapshots: [], backup: null, events: [], history: [], settings: { revision: 0, files: {}, secrets: {} } });
  w.history ??= Array.from({ length: 143 }, (_, i) => ({ time: (t - (143 - i) * 600) * 1000, host: (3300 + 190 * Math.sin(i / 9) + (i > 96 && i < 102 ? 420 : 0)) * 1024, workers: (1780 + 130 * Math.sin(i / 9)) * 1024 })).filter((_, i) => i < 50 || i > 58);
  return w;
}
let w = world();
const sessions = new Map();
const tickets = new Set();
const log = (vm, action, ok = true) => w.events.unshift({ vm, action, result: ok ? "ok" : "error", at: now() });
const find = (id) => {
  const v = w.vms.find((v) => v.id === id);
  need(v, "Unknown VM", 404);
  return v;
};
const up = (v) => {
  const pss = (v.policy?.guest_mib ?? 128) * 0.75 * 1024;
  Object.assign(v, { state: "active", result: "success", healthy: true, paused: false, pid: 2000 + Math.floor(Math.random() * 30000), pss, peak: Math.round((pss / 1024) * 1.4) });
};
const down = (v) => Object.assign(v, { state: "inactive", healthy: false, pid: null, pss: null });
const free = () => need(!w.working && w.backup?.phase !== "running", "An operation is pending.", 502);
const tied = (id) => !!w.network?.enabled && (id === 3 || id === 4);

function state() {
  const wobble = () => Math.round((Math.random() - 0.5) * 6000);
  const vms = w.vms.map(({ peak, policy, ...v }) => ({
    ...v, policy, app: policy ? names[policy.profile] : "Zola", assigned: policy?.guest_mib ?? 128, pss: v.pss && v.pss + wobble(),
    cgroup: v.pid ? { current: v.pss * 1024 * 1.12, peak: Math.max(peak, (v.pss / 1024) * 1.15) * MIB, max: policy ? String(policy.limit_mib * MIB) : "max", swapMax: "0" } : null,
  }));
  const total = 7.6 * 1024 * 1024;
  const used = 1500 * 1024 + vms.reduce((n, v) => n + (v.pss ?? 0), 0) + wobble();
  return {
    vms, history: w.history, working: w.working, task: w.task, network: w.network, snapshots: w.snapshots, catalog,
    schedule: { daily: "03:30", keep: 7, reserve_mib: 2048 }, backup: w.backup, budget: 3072, total: Math.round(total), available: Math.round(total - used), temp: 51200,
    events: w.events.slice(0, 40).map(({ vm, ...e }) => ({ ...e, name: w.vms.find((v) => v.id === vm)?.name ?? null })),
  };
}

const reserved = /^(OPENCODE_|TRINE_|PATH$|HOME$|DATABASE_URL$)/;
const slug = /^[a-zA-Z0-9][a-zA-Z0-9_-]{0,47}$/;
/** Checks a job the way the Pi does and returns [id, message, apply]. Throwing in `apply` fails the job. */
const budget = (extra) => need(w.vms.reduce((n, v) => n + (v.policy?.autostart ? v.policy.limit_mib : 0), 0) + extra <= 3072, "autostart budgets exceed 3072 MiB on this Pi", 502);
const jobs = {
  configure({ id, backup, autostart, restart, weight, limit_mib }) {
    const v = find(id);
    need([25, 100, 400].includes(weight) && limit_mib >= v.policy.guest_mib + 32 && limit_mib <= 1536, "Invalid maintenance request.");
    budget((autostart ? limit_mib : 0) - (v.policy.autostart ? v.policy.limit_mib : 0));
    return [id, "Resource and backup settings saved", () => Object.assign(v.policy, { backup, autostart, restart, weight, limit_mib })];
  },
  archive({ id, archived }) {
    const v = find(id);
    need(id > 5 && v.policy?.profile === "zola", "Invalid operation");
    return [id, archived ? "Site removed. Its disk and backup preference are retained." : "Site restored. Start it when ready.", () => {
      Object.assign(v.policy, { archived, autostart: false, restart: !archived });
      down(v);
    }];
  },
  install: ({ name, backup, autostart }) => add(name, backup, autostart),
  clone({ id, name, backup, autostart }) {
    need(find(id).healthy, "Start the VM before this operation");
    return add(name, backup, autostart);
  },
  restore({ id, snapshot }) {
    const v = find(id);
    need(v.policy && !tied(id) && w.snapshots.some((s) => s.id === snapshot && s.apps.includes(id)), "Invalid maintenance request.");
    return [id, "Data restored. The previous disk is retained.", () => {
      if (v.state !== "inactive") up(v);
      v.undo = true;
    }];
  },
  undo({ id }) {
    const v = find(id);
    need(v.undo && !tied(id), "Invalid maintenance request.");
    return [id, "The previous disk is back.", () => {
      v.undo = false;
      if (v.state !== "inactive") up(v);
    }];
  },
  update({ id, image }) {
    const v = find(id);
    const next = catalog.find((r) => r.image_sha256 === image && r.profile === v.policy.profile);
    need(next && v.healthy && !tied(id), "Invalid maintenance request.");
    return [id, "Release changed. The data disk was kept.", () => {
      Object.assign(v.policy, { version: next.version, image_sha256: image, packaged: next.packaged });
      up(v);
    }];
  },
  environment({ id, set, remove }) {
    const v = find(id);
    const keys = Object.keys(set);
    need(v.policy?.packaged && keys.every((k) => /^[_A-Za-z][_A-Za-z0-9]{0,95}$/.test(k) && !reserved.test(k)), "Invalid maintenance request.");
    need(!Object.values(w.settings.secrets).some((s) => s.grants[id] in set), "Variable already used by this app. Choose another name.", 502);
    return [id, "Environment saved.", () => {
      for (const k of remove) delete w.env[id][k];
      Object.assign(w.env[id], set);
      if (v.pid) up(v);
    }];
  },
  settings({ revision, edit }) {
    const s = w.settings;
    const { op, path, body, name, value, id, variable } = edit;
    const secret = s.secrets[name];
    if (op === "save_file") {
      need(path === "opencode.json" || /^commands\/[a-zA-Z0-9][\w-]{0,47}\.md$/.test(path), "Use opencode.json or commands/name.md.");
      need(!/^commands\/(init|goal|review|automation)\.md$/i.test(path), "That command is built into OpenCode. Choose another name.");
      if (path === "opencode.json") need(!("server" in JSON.parse(body)), "Unsupported field. Use a listed OpenCode setting. Keep credentials in Shared secrets.");
    } else if (op !== "delete_file") need(slug.test(name), "Use up to 48 letters, digits, dashes or underscores. Start with a letter or digit.");
    if (op === "grant") need(!reserved.test(variable) && /^[_A-Za-z]\w*$/.test(variable) && id > 2 && id < 7, "Choose an eligible app and an unreserved variable name.");
    need(revision === s.revision, "Settings changed. Reopen this panel to load the latest version.", 502);
    if (op === "create") need(!secret, "This secret already exists.", 502);
    if (op === "delete") need(!Object.keys(secret.grants).length, "Revoke this secret from every app first.", 502);
    const ids = op.endsWith("_file") ? [6] : op === "rotate" ? Object.keys(secret.grants).map(Number) : id ? [id] : [];
    return [ids[0] ?? null, "Settings saved.", () => {
      s.revision++;
      if (op === "save_file") s.files[path] = body;
      if (op === "delete_file") delete s.files[path];
      if (op === "create") s.secrets[name] = { value, grants: {} };
      if (op === "grant") secret.grants[id] = variable;
      if (op === "revoke") delete secret.grants[id];
      if (op === "delete") delete s.secrets[name];
      for (const i of ids) if (find(i).pid) up(find(i));
    }];
  },
  connect: () => link("Git can send mail through Local mail.", (n) => ({ enabled: true, forward: "authenticated", reverse: "denied", generation: n + 1, tested: now() })),
  rotate: () => link("Mail credential rotated.", (n) => ({ ...w.network, generation: n + 1, tested: now() })),
  disconnect: () => link("Mail access revoked.", (n) => ({ enabled: false, forward: "denied", reverse: "denied", generation: n, tested: now() })),
  probe: () => link("Connection test passed.", (n) => ({ enabled: false, forward: "denied", reverse: "denied", generation: n, ...w.network, tested: now() })),
};
const link = (message, next) => [3, message, () => (w.network = next(w.network?.generation ?? 0))];
function add(name, backup, autostart) {
  need(typeof name === "string" && name && name.length <= 36, "Invalid maintenance request.");
  const id = Math.max(...w.vms.map((v) => v.id)) + 1;
  need(id <= 16 && !w.vms.some((v) => v.name.toLowerCase() === name.toLowerCase()), "Occupied name or slot", 502);
  budget(autostart ? 192 : 0);
  return [id, "Installed Zola in VM " + id + ". The site is healthy.", () => {
    const v = { id, name, policy: { ...catalog[0], id, name, backup, autostart }, restarts: 0, undo: false };
    up(v);
    w.vms.push(v);
  }];
}
const kindOf = (job) => (job.kind === "archive" && !job.archived ? "reattach" : job.kind !== "settings" ? job.kind : { save_file: "files", delete_file: "files", grant: "grant", revoke: "revoke" }[job.edit.op] ?? "secrets");
function manage(job) {
  need(jobs[job.kind], "Invalid maintenance request.");
  free();
  const [id, message, apply] = jobs[job.kind](job);
  w.working = true;
  const here = w;
  setTimeout(() => {
    apply();
    here.working = false;
    here.task = { phase: "complete", kind: kindOf(job), id, message, at: now() };
    log(id, kindOf(job));
  }, w.speed);
  return { ok: true };
}
function backup() {
  free();
  const here = w;
  const apps = w.vms.filter((v) => v.policy?.backup && !v.policy.archived);
  const steps = [...apps.map((v, count) => ({ slot: v.id, count })), { slot: null, count: apps.length }];
  const started = now();
  const next = () => {
    const step = steps.shift();
    if (step) {
      here.backup = { ...here.backup, phase: "running", started, total: apps.length, ...step };
      setTimeout(next, here.speed / 2);
      return;
    }
    // The stand-in treats an app that has failed as one with a damaged disk.
    const skipped = apps.filter((v) => v.state === "failed").map((v) => v.id);
    here.snapshots.unshift({ id: token(), time: new Date().toISOString(), apps: apps.map((v) => v.id).filter((id) => !skipped.includes(id)), controller: true });
    here.backup = { phase: "complete", started, last: now(), bytes: 3.1 * MIB, sets: here.snapshots.length, skipped };
    for (const id of skipped) log(id, "copy", false);
    log(null, "backup");
  };
  next();
  return { ok: true };
}
function mail({ auth, action, to, subject, body }) {
  const [address, password] = Buffer.from(auth, "base64").toString().split(":");
  need(password === "mail", "Mailbox sign-in failed. Check the account and password.", 403);
  if (action === "send") {
    w.mail.unshift({ id: token(), subject, body, to, from: address, at: new Date().toISOString(), truncated: false });
    return { ok: true };
  }
  return { address, messages: w.mail.filter((m) => (action === "sent" ? m.from : m.to) === address) };
}
async function operate(v, op) {
  need(["start", "stop", "restart"].includes(op), "Unknown action");
  free();
  need(!v.policy?.archived, "Restore the archived app first", 502);
  await new Promise((r) => setTimeout(r, w.speed / 2));
  if (op === "stop") {
    down(v);
    v.paused = !!v.policy;
  } else up(v);
  log(v.id, op);
  return { ok: true };
}
function route(method, path, body) {
  const [, id, op] = /^\/api\/vms\/(\d+)\/(\w+)$/.exec(path) ?? [];
  if (id) {
    const v = find(Number(id));
    if (method === "POST") return operate(v, op);
    if (op === "logs") return { text: v.pid ? "Dec 22 03:31:02 whitefield worker[" + v.pid + "]: guest ready in 1.9 s\nDec 22 03:31:02 whitefield worker[" + v.pid + "]: health check passed" : "" };
    if (op === "environment") return { names: Object.keys(w.env[id] ?? {}).sort() };
  }
  if (method === "GET" && path === "/api/state") return state();
  if (method === "GET" && path === "/api/settings") return { ...w.settings, secrets: Object.entries(w.settings.secrets).map(([name, s]) => ({ name, grants: s.grants })) };
  if (method === "POST" && path === "/api/manage") return manage(body);
  if (method === "POST" && path === "/api/backup") return backup();
  if (method === "POST" && path === "/api/mail") return mail(body);
  if (method === "POST" && path === "/api/vms") {
    const name = (body.name ?? "").trim();
    need(name && name.length <= 36, "Choose a name of 1–36 characters.");
    const next = Math.max(...w.vms.map((v) => v.id)) + 1;
    need(next <= 16 && !w.vms.some((v) => v.name.toLowerCase() === name.toLowerCase()), "Use a unique name. This Pi supports 16 slots.", 409);
    w.vms.push({ id: next, name, policy: null, state: "inactive", healthy: false, paused: false, undo: false, restarts: null, pid: null, pss: null, peak: 0 });
    log(next, "create");
    return { id: next };
  }
  throw new Refused(404, "Not found");
}

const dist = fileURLToPath(new URL("dist/", import.meta.url));
const types = { "index.html": "text/html; charset=utf-8", "app.js": "text/javascript", "app.css": "text/css", "sans.woff2": "font/woff2", "serif.woff2": "font/woff2" };
export async function serve({ dev = false } = {}) {
  const server = http.createServer(async (req, res) => {
    const path = req.url.split("?")[0];
    const send = (status, body, headers = {}) => res.writeHead(status, { "Content-Type": "application/json", "Cache-Control": "no-store", ...headers }).end(typeof body === "string" || Buffer.isBuffer(body) ? body : JSON.stringify(body));
    try {
      let text = "";
      for await (const chunk of req) text += chunk;
      if (path === "/fake" && req.method === "POST") {
        const { scenario, speed, ...rest } = JSON.parse(text || "{}");
        if (scenario) w = world(scenario, speed);
        Object.assign(w, rest);
        return send(200, { ok: true });
      }
      if (w.down) return req.socket.destroy();
      const h = req.headers;
      if (h.host !== HOST || (h.origin && h.origin !== ORIGIN) || (req.method === "POST" && (h.origin !== ORIGIN || h["x-trine"] !== "1"))) return send(403, "");
      if (path.startsWith("/api/")) {
        const body = text ? JSON.parse(text) : {};
        if (path === "/api/ticket" || path === "/api/login") {
          if (body.key !== KEY && !(path === "/api/login" && tickets.delete(body.ticket))) return send(401, { error: "Invalid key or expired sign-in link." });
          const fresh = token();
          if (path === "/api/ticket") return tickets.add(fresh), send(200, { ticket: fresh });
          const view = token();
          sessions.set(fresh, view);
          return send(200, { session: fresh }, { "Set-Cookie": "trine=" + view + "; Path=/api/vms; HttpOnly; SameSite=Strict; Max-Age=28800" });
        }
        const site = /^\/api\/vms\/(\d+)\/site$/.exec(path);
        const view = /(?:^|; )trine=([a-f0-9]+)/.exec(h.cookie ?? "")?.[1];
        if (!sessions.has(h["x-trine-session"]) && !(site && [...sessions.values()].includes(view))) return send(401, { error: "Connect to your Pi to continue." });
        if (path === "/api/logout") return sessions.delete(h["x-trine-session"]), send(200, { ok: true });
        if (site) return send(200, "<!doctype html><title>" + find(Number(site[1])).name + "</title><h1>Hello from the fake Pi</h1>", { "Content-Type": "text/html", "Content-Security-Policy": "sandbox; default-src 'none'" });
        return send(200, await route(req.method, path, body));
      }
      if (dev) return dev(req, res);
      const file = path === "/" ? "index.html" : path.slice(1);
      if (!types[file]) return send(404, "");
      send(200, readFileSync(dist + file), {
        "Content-Type": types[file],
        "Content-Security-Policy": "default-src 'self'; frame-ancestors 'none'; object-src 'none'; base-uri 'none'; form-action 'self'; style-src 'self' 'unsafe-inline'",
      });
    } catch (e) {
      send(e.status ?? 500, { error: e.message });
    }
  });
  if (dev) {
    const vite = await (await import("vite")).createServer({ server: { middlewareMode: true, hmr: { server } } });
    dev = vite.middlewares;
  }
  await new Promise((ready, fail) => server.once("error", fail).listen(PORT, "127.0.0.1", ready));
  return server;
}
if (process.argv[1] === fileURLToPath(import.meta.url)) {
  await serve({ dev: process.argv.includes("--dev") });
  console.log(ORIGIN + "\nKey: " + KEY);
}
