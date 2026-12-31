// Apps inside Trine's page. An app's page runs in a frame at the window's address, a website of its own
// with next to nothing on it, and what it asks for comes through here to the server. The files that are
// there are in src/window.
//
// Why two addresses: a browser keeps pages of different origins apart. An app is anyone's code, and so it
// can't get at this page, with the phone's key, the finger and all that the owner may do. It can only ask
// for something, and which app and which phone that is for is written down here. All apps have the
// window's address, so only one is ever open, and what it left in the browser is gone before the next one
// comes. Its cookies never get here: the server keeps them, for each phone and app.
import type { Talk } from "./link/link.js";
import { later, shows, talk, within } from "./way";

/** What there is to see: the app, or why not. The server says the three in the middle. */
export type Shown = "opening" | "open" | "stopped" | "refused" | "nobody" | "away" | "elsewhere" | "never";
type Asked = { method: string; path: string; headers: [string, string][]; body: Blob | null; page: boolean; socket?: boolean };

const PATIENCE = 4000;
const PIECE = 256 * 1024;
let pipe: HTMLIFrameElement | null = null;
let ready = () => {};
/** Ends each request that is under way. */
const talks = new Set<() => Promise<void>>();
let now: { app: string; show: (shown: Shown) => void } | null = null;

addEventListener("message", ({ origin, source, data, ports }) => {
  if (origin !== shows) return;
  if (/^https?:/.test(data.leave ?? "")) open(data.leave, "_blank", "noopener,noreferrer");
  if (source !== pipe?.contentWindow) return;
  if (data.ready) ready();
  else if (data.ask && now) void serve(now.app, data.ask, ports[0], now.show);
});

/** A window without anything of an earlier app, which is gone from it by now. */
async function clean() {
  pipe?.remove();
  pipe = Object.assign(document.createElement("iframe"), { hidden: true, src: shows + "/_trine/pipe.html?" + Date.now() });
  const there = new Promise<void>((go) => (ready = go));
  document.body.append(pipe);
  await within(PATIENCE, there);
}
let release = () => {};
/** The window's helper serves one Trine at a time, but a browser can have it open twice. */
const alone = () =>
  new Promise<void>((go, no) => {
    const hold = () => new Promise<void>((done) => (go(), (release = done)));
    navigator.locks.request("trine-window", { signal: AbortSignal.timeout(1000) }, hold).catch(no);
  });
class Elsewhere extends Error {}
let last = Promise.resolve();
const inTurn = (run: () => Promise<void>) => (last = last.catch(() => {}).then(run));

/** Gets the window ready for this app. */
export const openApp = (app: string, show: (shown: Shown) => void) =>
  inTurn(async () => {
    await alone().catch(() => {
      throw new Elsewhere();
    });
    await clean();
    now = { app, show };
  }).catch((e) => {
    show(e instanceof Elsewhere ? "elsewhere" : "never");
    throw e;
  });
export function closeApp() {
  now = null;
  // A page that is gone doesn't say so.
  for (const end of talks) void end().catch(() => {});
  return inTurn(async () => {
    if (!pipe) return;
    await clean().catch(() => {});
    pipe.remove();
    pipe = null;
    release();
  });
}

/** One thing the app asks for. It takes the answer piece by piece, each when it has room for it. */
async function serve(app: string, { body, ...asked }: Asked, port: MessagePort, show: (shown: Shown) => void) {
  const say = (shown: Shown) => asked.page && show(shown);
  const asks = talk(app, JSON.stringify({ socket: false, ...asked, size: body?.size }));
  const end = async () => {
    talks.delete(end);
    await (await asks).talk.end();
  };
  talks.add(end);
  port.onmessage = async ({ data }) => {
    try {
      const { talk } = await asks;
      if (data === "stop") return await end();
      if (data !== "more") return await talk.say(data);
      const chunk = await talk.next();
      port.postMessage({ chunk });
      if (!chunk) await end();
    } catch {
      void end().catch(() => {});
      port.postMessage({ error: true });
    }
  };
  try {
    const { talk, head } = await asks;
    if (body) void send(talk, body).catch(() => {});
    const { status, headers } = await head;
    const instead = headers.find(([name]) => name === "trine-instead")?.[1];
    say((instead as Shown | undefined) ?? "open");
    port.postMessage({ status, headers });
  } catch {
    void end().catch(() => {});
    say("away");
    port.postMessage({ error: true });
  }
}
async function send(talk: Talk, body: Blob) {
  for (let at = 0; at < body.size; at += PIECE) await talk.say(new Uint8Array(await body.slice(at, at + PIECE).arrayBuffer()));
}

/**
 * Some apps only run where the browser has closed the page off from all others. The helper in sw.js does
 * that, from the first load after it is there. A page that is closed off can only show what says so, which
 * the window's own helper does. So both come first, and if the window's is gone, a page that isn't closed
 * off gets it again. Whatever fails here, Trine itself still works.
 */
export async function prepare() {
  if (!shows) return;
  const tries = Number(sessionStorage.getItem("trine-tries") ?? 0);
  const both = Promise.all([openApp("", () => {}), within(PATIENCE, navigator.serviceWorker?.ready ?? later(PATIENCE))]);
  const got = await both.then(
    () => true,
    () => false,
  );
  await closeApp();
  if (got === crossOriginIsolated || tries > 2) return sessionStorage.removeItem("trine-tries");
  sessionStorage.setItem("trine-tries", String(tries + 1));
  const to = location.pathname + (got ? "" : "?plain");
  if (to === location.pathname + location.search) location.reload();
  else location.replace(to + location.hash);
  await new Promise(() => {});
}
