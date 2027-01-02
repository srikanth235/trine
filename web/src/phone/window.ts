// Apps inside Trine's page. An app's page runs in a frame at the window's address, a website of its own
// with next to nothing on it, and what it asks for comes through here to the server. The files that are
// there are in src/window.
//
// Why two addresses: a browser keeps pages of different origins apart. An app is anyone's code, and so it
// can't get at this page, with the device's key, the finger and all that the owner may do. It can only ask
// for something, and which app and which device that is for is written down here. All apps have the
// window's address, so only one is ever open, and what it left in the browser is gone before the next one
// comes. Its cookies never get here: the server keeps them, for each device and app.
import { type Asked, find, type Head, keeper, sweep, tidy } from "./kept";
import type { Talk } from "./link/link.js";
import { later, shows, talk, within } from "./way";

/** What there is to see: the app, or why not. The server says the three in the middle. */
export type Shown = "opening" | "open" | "stopped" | "refused" | "nobody" | "away" | "elsewhere" | "never";
/** Where an answer comes from. */
type Source = Pick<Talk, "next" | "say" | "end">;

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
  if (data.drawn) now?.show("open");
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
    await tidy();
    release();
  });
}

const still = ({ body }: Response): Source => {
  const reader = body?.getReader();
  return { next: async () => (await reader?.read())?.value, say: async () => {}, end: async () => reader?.cancel() };
};
/** The app has all that it asked for, or keeps something open. */
export async function quiet() {
  for (let tries = 0; !tries || (talks.size && tries < 60); tries++) await later(1000);
}
/** One thing the app asks for. It takes the answer piece by piece, each when it has room for it. */
async function serve(app: string, asked: Asked, port: MessagePort, show: (shown: Shown) => void) {
  const { body, ...rest } = asked;
  const had = await find(app, asked);
  const headers = [...asked.headers, ...(had?.check ?? [])];
  const asks = had?.fresh ? null : talk(app, JSON.stringify({ socket: false, ...rest, headers, size: body?.size }));
  let source: Promise<Source> = asks ? asks.then(({ talk }) => talk) : Promise.resolve(still(had!.kept));
  let keep: ReturnType<typeof keeper> = null;
  const end = async () => {
    talks.delete(end);
    await (await source).end();
  };
  talks.add(end);
  port.onmessage = async ({ data }) => {
    try {
      const from = await source;
      if (data === "stop") return await end();
      if (data !== "more") return await from.say(data);
      const chunk = await from.next();
      void keep?.(chunk).catch(() => {});
      port.postMessage({ chunk });
      if (!chunk) await end();
    } catch {
      void end().catch(() => {});
      port.postMessage({ error: true });
    }
  };
  const give = ({ status, headers }: Head) => port.postMessage({ status, headers });
  const giveKept = () => give({ status: 200, headers: [...had!.kept.headers] });
  try {
    if (!asks) return giveKept();
    const { talk, head } = await asks;
    if (body) void send(talk, body).catch(() => {});
    const said = await head;
    if (had && said.status === 304) {
      source = Promise.resolve(still(had.kept));
      giveKept();
      return await talk.end();
    }
    const instead = said.headers.find(([name]) => name === "trine-instead")?.[1];
    if (asked.page && instead) show(instead as Shown);
    keep = keeper(app, asked, said);
    give(said);
  } catch {
    void end().catch(() => {});
    if (asked.page) show("away");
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
  void sweep().catch(() => {});
  if (got === crossOriginIsolated || tries > 2) return sessionStorage.removeItem("trine-tries");
  sessionStorage.setItem("trine-tries", String(tries + 1));
  const to = location.pathname + (got ? "" : "?plain");
  if (to === location.pathname + location.search) location.reload();
  else location.replace(to + location.hash);
  await new Promise(() => {});
}
