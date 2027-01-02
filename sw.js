// Keeps the page on the device, so that it opens at once and also when its website is away. The website's
// own page goes first, so an old one is never opened when a new one can be had.
const NOW = "trine-2dd769c5f574";
const FILES = ["assets/index-RrMAJwr0.js","assets/jsQR-DM8Up4lv.js","assets/link_bg-PldS87Jk.wasm","assets/main-C2mQ5hZE.css","assets/main-JjdytEmg.js","icon-192.png","icon-512.png","icon.svg","./","manifest.webmanifest","sans.woff2"];
const PATIENCE = 2500;
// Some apps only run where the page around them is closed off from all others: see window.ts.
const SHOWS_APPS = false;
const alone = /Chrome|Firefox/.test(navigator.userAgent) ? "credentialless" : "require-corp";
function closedOff({ body, headers }) {
  const more = new Headers(headers);
  more.set("cross-origin-opener-policy", "same-origin");
  more.set("cross-origin-embedder-policy", alone);
  return new Response(body, { headers: more });
}

oninstall = (e) => {
  skipWaiting();
  // Straight from the website: the browser's own cache may still have yesterday's.
  e.waitUntil(caches.open(NOW).then((cache) => cache.addAll(FILES.map((file) => new Request(file, { cache: "reload" })))));
};
onactivate = (e) => {
  const old = (name) => name.startsWith("trine") && name !== NOW;
  e.waitUntil(caches.keys().then((names) => Promise.all(names.filter(old).map((name) => caches.delete(name)))));
};
const newest = async (url) => {
  const fresh = fetch(url, { cache: "no-cache" }).then((answer) => (answer.ok ? answer : Promise.reject(Error("no page"))));
  const late = new Promise((_, no) => setTimeout(no, PATIENCE));
  return Promise.race([fresh, late]).catch(async () => (await caches.match("./", { cacheName: NOW })) ?? fresh);
};
onfetch = (e) => {
  const { method, mode, url } = e.request;
  const { origin, search } = new URL(url);
  if (method !== "GET" || origin !== location.origin) return;
  if (mode !== "navigate") return e.respondWith(caches.match(e.request, { cacheName: NOW }).then((kept) => kept ?? fetch(e.request)));
  const page = newest(url);
  e.respondWith(SHOWS_APPS && search !== "?plain" ? page.then(closedOff) : page);
};
