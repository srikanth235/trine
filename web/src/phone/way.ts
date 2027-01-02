// The way to the owner's server, over iroh. It stays open for as long as the page is used, and is found
// again after the device slept or changed networks.
import type { Way } from "../way";
import init, { Phone, type Home } from "./link/link.js";
import wasm from "./link/link_bg.wasm?url";
import { forget, held, keep, makeLock, ownRelay, passkey, signer } from "./lock";

/** The website that apps are shown at. An app that shared this page's address could do all that this page can. */
export const shows = WINDOW === location.origin ? "" : WINDOW;
const loaded = init({ module_or_path: wasm });
/** Longer than this without use, it may have ended without a word. */
const STALE = 15000;
const PONG = 2500;
/** How long to look for the server where it was last, and how long everywhere. */
const HINT = 6000;
const DIAL = 20000;
/** How long someone who mistyped a code waits to hear it. */
const FIND = 10000;
/** How long a code works, in seconds. It comes to something else in each ten minutes of the clock. */
const CODE = 600;
export const later = (ms: number) => new Promise<void>((go) => setTimeout(go, ms));
export const within = <T>(ms: number, what: Promise<T>) => Promise.race([what, later(ms).then(() => Promise.reject(Error("no answer in time")))]);
const named = (e: unknown, name: string) => e instanceof Error && e.name === name;

let phone: { relay: string | null; end: Promise<Phone> } | null = null;
let home: Home | null = null;
let used = 0;
let opening: Promise<Home> | null = null;

const relayIn = (key: string) => key.split("@")[1] ?? null;
function start(relay: string | null) {
  if (phone?.relay !== relay) phone = null;
  phone ??= { relay, end: loaded.then(() => Phone.start(relay ?? undefined)) };
  const { end } = phone;
  end.catch(() => (phone = null));
  return within(DIAL, end);
}
/** While the owner still looks at the first screen, the page already gets to its relay. */
export const warmUp = (code: string) => void start(code ? relayIn(code) : ownRelay()).catch(() => {});

/** Called when the owner shut this device out. Only a new code lets it in again. */
export const on = { shutOut: () => {}, leave: () => {} };
function shutOut() {
  forget();
  home = null;
  on.shutOut();
}
/** Nothing of the server stays here. It takes this device off its list too, unless it can't be told now. */
export async function leave() {
  const at = home;
  home = null;
  if (at && held()?.signedIn) await within(PONG, at.ask(JSON.stringify({ op: "sign_out" }))).catch(() => {});
  forget();
  at?.end();
}
/** The server answers, or at least something else of it comes. On a slow line an answer can wait long. */
async function ping(at: Home) {
  const before = at.heard();
  await within(PONG, at.ping()).catch((e) => at.heard() > before || Promise.reject(e));
}
async function reach(): Promise<Home> {
  if (home && !home.is_over()) {
    if (Date.now() - used < STALE) return home;
    try {
      await ping(home);
      used = Date.now();
      return home;
    } catch {
      home.end();
      // Its way to the relay may be as dead.
      phone = null;
    }
  }
  if (home?.is_shut_out()) shutOut();
  home = null;
  const kept = held();
  if (!kept) throw Error("not paired");
  try {
    const end = await start(relayIn(kept.key));
    const stranger = (e: unknown) => (named(e, "Stranger") ? Promise.reject(e) : null);
    if (kept.relay) home = await within(HINT, end.dial(kept.key, undefined, kept.relay)).catch(stranger);
    home ??= await within(DIAL, end.dial(kept.key));
  } catch (e) {
    if (named(e, "Stranger")) shutOut();
    throw e;
  }
  used = Date.now();
  const relay = home.relay() ?? null;
  if (relay && relay !== kept.relay) void keep({ relay });
  return home;
}

/** Asks now and then whether the server is still there, so that a long wait isn't for nothing. */
async function there<T>(at: Home, answer: Promise<T>): Promise<T> {
  let done = false;
  const gone = async () => {
    for (let error: unknown; ; ) {
      await later(2000);
      if (!done) await ping(at).catch((e) => (error = e));
      if (done) return new Promise<never>(() => {});
      if (!error) continue;
      at.end();
      throw error;
    }
  };
  return Promise.race([answer, gone()]).finally(() => (done = true));
}

/** No server has this code. */
export class Nobody extends Error {}
/** What the picture beside this code has in it. */
export async function find(typed: string): Promise<string> {
  const end = await start(RELAY || null);
  await within(DIAL, end.online());
  const now = Date.now() / 1000;
  // The server made it in these ten minutes or the ones before, or in the next if a clock is off. Working each
  // one out stops a slow phone for a second. So the likely one gets its answer before the next begins.
  let over = false;
  const looks = [0, -CODE, CODE].map(async (off, i) => {
    await later(50 + i * 1500);
    if (over) throw Error("found already");
    return end.find(typed, now + off);
  });
  return within(FIND, Promise.any(looks))
    .catch(() => Promise.reject(new Nobody()))
    .finally(() => (over = true));
}

/** This page may only call the relays that it was built for. */
export class OwnRelay extends Error {}
/**
 * Makes this device its person's. Whoever has the code is them: it is only shown to the owner, and works
 * once. So the lock comes first, and what the code brings is locked away as soon as it is here: nobody can
 * read it, and loading the page again loses nothing.
 */
export async function connect(code: string) {
  const relay = relayIn(code);
  if (relay && new URL(relay).origin !== RELAY) throw new OwnRelay();
  await makeLock();
  const end = await start(relay);
  // The server opens its door only when it makes the code, and may take a moment to be found.
  for (const until = Date.now() + DIAL; ; await later(1000)) {
    try {
      home = await within(DIAL, end.dial(code, passkey()));
      break;
    } catch (e) {
      if (named(e, "Stranger") || named(e, "Refused") || Date.now() > until) throw e;
    }
  }
  used = Date.now();
  await keep({ key: home.key(), relay: home.relay() ?? null, signedIn: true, family: home.is_family() });
}

/** Opens the way when it isn't, once for all who wait for it. */
const reached = () => (opening ??= reach().finally(() => (opening = null)));
/** What the app in the window asks of its server, and the head of the answer: see window.ts. */
export async function talk(app: string, asked: string) {
  const at = await reached();
  const talk = await at.talk(app, shows, asked);
  const head = there(at, talk.head()).then((head) => {
    used = Date.now();
    return JSON.parse(head) as { status: number; headers: [string, string][] };
  });
  return { talk, head };
}

export const onPhone: Way = {
  onPhone: true,
  opens: !!shows,
  // The server knows this device by its token, which goes with everything it asks. The page only remembers
  // whether that is enough by now.
  session: {
    get: () => (held()?.signedIn ? "phone" : null),
    set: () => void keep({ signedIn: true }),
    clear: () => void (held() && keep({ signedIn: false })),
  },
  async ask(request, _, ms) {
    const at = await reached();
    try {
      const { status, text } = await within(ms, there(at, at.ask(request)));
      used = Date.now();
      if (status === 401 && held()?.signedIn) {
        // The server forgets a device a moment before it hangs up on it.
        await later(1000);
        if (at.is_shut_out()) throw Error("shut out");
      }
      return { status, text };
    } catch (e) {
      if (at.is_shut_out() && at === home) shutOut();
      throw e;
    }
  },
  lost: "Your server didn’t answer. It may be off, or this device may be offline.",
  // This page is one file, so its place in the dashboard comes after #. The website isn't told.
  here: () => (location.hash.startsWith("#/") ? location.hash.slice(1) : "/"),
  address: (path) => "#" + path,
  leave: () => on.leave(),
  signer,
};
