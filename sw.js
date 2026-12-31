// Keeps the page on the phone, so that it opens at once and without its website.
const now = "trine-8ca914ee3ae5", files = ["icon-192.png","icon-512.png","icon.svg","keep.js","manifest.webmanifest","sans.woff2","serif.woff2","assets/index-25f1dTKo.css","assets/index-52GWJyUN.js","assets/jsQR-qSjYp8gX.js","assets/link_bg-B1IuDhfC.wasm","./"];
oninstall = (e) => (skipWaiting(), e.waitUntil(caches.open(now).then((c) => c.addAll(files))));
onactivate = (e) => e.waitUntil(caches.keys().then((all) => Promise.all(all.filter((k) => k !== now).map((k) => caches.delete(k)))).then(() => clients.claim()));
onfetch = (e) => {
  const at = new URL(e.request.url);
  if (e.request.method !== "GET" || at.origin !== location.origin) return;
  e.respondWith(caches.match(e.request.mode === "navigate" ? "./" : e.request).then((had) => had ?? fetch(e.request)));
};
