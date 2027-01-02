// What an app lets a browser keep. The window can't keep it: the next app there could change it. So this page
// does, where no app gets at it. Its programs, which are most of what an app loads, stay for the next
// time, so that it opens soon, also far from home. The rest, such as pictures, goes when the app closes.
//
// Nothing of it can run in this page. It goes by names at a host that isn't there, so nothing here asks for it.

export type Asked = { method: string; path: string; headers: [string, string][]; body: Blob | null; page: boolean; socket?: boolean };
export type Head = { status: number; headers: [string, string][] };

const [PROGRAMS, OPEN] = ["programs", "open"];
const MONTH = 30 * 24 * 3600 * 1000;
const MOST = 20 * 1024 * 1024;
const isProgram = (type: string | null) => /^(text\/(css|javascript)|application\/(javascript|wasm)|font\/)/.test(type ?? "");
const place = (app: string, path: string) => `https://${app}.invalid${path}`;
/** The app may ask for a part, or for what is new. */
const plain = ({ method, headers, page, socket }: Asked) =>
  method === "GET" && !page && !socket && !headers.some(([name]) => /^(range|cache-control|if-.*)$/i.test(name));

/** What there is of it, and what the app has to be asked first when it may be old. */
export async function find(app: string, asked: Asked) {
  const kept = plain(asked) ? await caches.match(place(app, asked.path)).catch(() => undefined) : undefined;
  if (!kept) return null;
  const says = (name: string, asks: string) => (kept.headers.has(name) ? [[asks, kept.headers.get(name)!] as [string, string]] : []);
  return { kept, fresh: Number(kept.headers.get("trine-until")) > Date.now(), check: [...says("etag", "if-none-match"), ...says("last-modified", "if-modified-since")] };
}
/** Takes the answer piece by piece, and nothing at its end. `null` when it isn't to be kept. */
export function keeper(app: string, asked: Asked, { status, headers }: Head) {
  const kept = new Headers(headers);
  const rule = kept.get("cache-control") ?? "";
  const seconds = /no-cache/.test(rule) ? 0 : Number(/max-age=(\d+)/.exec(rule)?.[1] ?? 0);
  // What it says is for everyone is as good as a part of it.
  const program = isProgram(kept.get("content-type")) || /\bpublic\b/.test(rule);
  const lasts = seconds > 0 || (program && (kept.has("etag") || kept.has("last-modified")));
  if (!plain(asked) || status !== 200 || !lasts || /no-store/.test(rule) || kept.has("trine-cookies")) return null;
  let [pieces, size]: [Uint8Array<ArrayBuffer>[], number] = [[], 0];
  return async (piece?: Uint8Array | null) => {
    size += piece?.length ?? 0;
    if (size > MOST) pieces = [];
    else if (piece) pieces.push(piece as Uint8Array<ArrayBuffer>);
    // Half of a script would break the app for as long as it is kept.
    else if (String(size) === kept.get("content-length")) {
      kept.set("trine-until", String(Date.now() + seconds * 1000));
      kept.set("trine-since", String(Date.now()));
      const cache = await caches.open(program ? PROGRAMS : OPEN);
      await cache.put(place(app, asked.path), new Response(new Blob(pieces), { headers: kept }));
    }
  };
}
/** The app was closed. */
export const tidy = () => caches.delete(OPEN);
/** An app's older versions leave theirs behind. */
export async function sweep() {
  const cache = await caches.open(PROGRAMS);
  for (const name of await cache.keys()) {
    const kept = await cache.match(name);
    if (Number(kept?.headers.get("trine-since")) < Date.now() - MONTH) await cache.delete(name);
  }
}
/** The device isn't this server's any more. */
export const forgetApps = () => Promise.all([PROGRAMS, OPEN].map((name) => caches.delete(name)));
