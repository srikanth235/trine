// Keeps the page on the phone, so that it opens at once and also when its website is away. The website's
// own page goes first, so an old one is never opened when a new one can be had.
const NOW = "trine-568b003b40c5";
const FILES = ["assets/index-D-g-z695.css","assets/index-yf9gDjpe.js","assets/jsQR-DEYXuxYl.js","assets/link_bg-B1nCbUo1.wasm","icon-192.png","icon-512.png","icon.svg","./","manifest.webmanifest","sans.woff2"];
const PATIENCE = 2500;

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
  return Promise.race([fresh, late]).catch(async () => (await caches.match("./")) ?? fresh);
};
onfetch = (e) => {
  const { method, mode, url } = e.request;
  if (method !== "GET" || new URL(url).origin !== location.origin) return;
  e.respondWith(mode === "navigate" ? newest(url) : caches.match(e.request).then((kept) => kept ?? fetch(e.request)));
};
