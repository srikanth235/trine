// The window's helper. It catches whatever the app's page asks for and has Trine's page get it from the
// server, by way of pipe.html. No app can put another helper in its place: a browser takes one from the
// window's website only.
// These two are in here, where no app can change what the next one gets.
const FILES = {};

oninstall = () => skipWaiting();
onactivate = (e) => e.waitUntil(clients.claim());

// Trine's page is closed off from all others, for apps that only run in such a page. It can only show what
// says that it may be shown there.
const alone = /Chrome|Firefox/.test(navigator.userAgent) ? "credentialless" : "require-corp";
function shown(headers) {
  if (!headers.has("cross-origin-embedder-policy")) headers.set("cross-origin-embedder-policy", alone);
  headers.set("cross-origin-resource-policy", "cross-origin");
  return { headers };
}
const blank = () => new Response("", shown(new Headers({ "content-type": "text/html" })));

onfetch = (e) => {
  const at = new URL(e.request.url);
  // Someone who opens this address by itself gets the website's own page.
  if (at.origin !== location.origin || e.request.destination === "document") return;
  const own = FILES[at.pathname];
  const type = at.pathname.endsWith(".js") ? "text/javascript" : "text/html";
  e.respondWith(own ? new Response(own, shown(new Headers({ "content-type": type }))) : answer(e, at));
};
// A WebSocket has nothing to do with a helper, so page.js sends its own request here.
onmessage = (e) => e.data?.ask && pass(e.data, e.ports);

async function pass(asked, ports) {
  const all = await clients.matchAll({ includeUncontrolled: true, type: "window" });
  // The one before may still be there for a moment. The address says when each was made.
  const pipes = all.filter((page) => new URL(page.url).pathname === "/_trine/pipe.html");
  const pipe = pipes.sort((a, b) => (a.url < b.url ? 1 : -1))[0];
  pipe?.postMessage(asked, ports);
  return !!pipe;
}
async function answer(e, at) {
  const { request } = e;
  const { method, signal } = request;
  const page = request.mode === "navigate";
  // A browser doesn't keep what a helper gives it, so each page would get everything anew.
  const kept = page || method !== "GET" ? null : await caches.match(request, { ignoreVary: true });
  if (kept?.headers.get("trine-until") > Date.now()) return kept;

  const body = method === "GET" || method === "HEAD" ? null : await request.blob();
  const headers = [...request.headers];
  if (request.referrer.startsWith(location.origin)) headers.push(["referer", request.referrer]);
  const { port1: port, port2 } = new MessageChannel();
  const [heard, waits] = [[], []];
  port.onmessage = ({ data }) => (waits.length ? waits.shift()(data) : heard.push(data));
  const next = () => (heard.length ? Promise.resolve(heard.shift()) : new Promise((go) => waits.push(go)));
  const stop = () => port.postMessage("stop");
  signal.addEventListener("abort", stop);
  if (!(await pass({ ask: { method, path: at.pathname + at.search, headers, body, page } }, [port2]))) return page ? blank() : Response.error();

  const head = await next();
  // Trine's page says what is wrong.
  if (!head.status) return page ? blank() : Response.error();
  const back = shown(new Headers(head.headers));
  const cookies = back.headers.get("trine-cookies");
  if (cookies && e.clientId) await tell(e.clientId, cookies);
  const to = back.headers.get("location");
  if (to) back.headers.set("location", new URL(to, at).href);
  const packed = back.headers.get("content-encoding") === "gzip";
  if (packed) for (const name of ["content-encoding", "content-length"]) back.headers.delete(name);
  back.status = head.status;
  if ([204, 205].includes(head.status) || (head.status > 299 && head.status < 400) || method === "HEAD") {
    stop();
    return new Response(null, back);
  }

  let over;
  e.waitUntil(new Promise((go) => (over = go)));
  let stream = new ReadableStream({
    async pull(to) {
      port.postMessage("more");
      const { chunk, error } = await next();
      if (chunk) return to.enqueue(chunk);
      over();
      if (error) to.error(new TypeError("The answer was cut off."));
      else to.close();
    },
    cancel() {
      over();
      stop();
    },
  });
  if (packed) stream = stream.pipeThrough(new DecompressionStream("gzip"));
  const rule = back.headers.get("cache-control") ?? "";
  const seconds = /no-store|no-cache/.test(rule) ? 0 : /max-age=(\d+)/.exec(rule)?.[1];
  const keeps = seconds > 0 && head.status === 200 && method === "GET" && !page && !cookies;
  if (keeps) back.headers.set("trine-until", Date.now() + seconds * 1000);
  const answer = new Response(stream, back);
  if (keeps) {
    const copy = answer.clone();
    e.waitUntil(caches.open("app").then((cache) => cache.put(request, copy)).catch(() => {}));
  }
  return answer;
}
/** The page may look for its cookies as soon as it has the answer that they came with. */
async function tell(id, cookies) {
  const page = await clients.get(id);
  const { port1, port2 } = new MessageChannel();
  const knows = new Promise((go) => (port1.onmessage = go));
  page?.postMessage({ trineCookies: cookies }, [port2]);
  await Promise.race([knows, new Promise((go) => setTimeout(go, 500))]);
}
