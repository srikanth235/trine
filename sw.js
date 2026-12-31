// Keeps the page on the phone, so that it opens at once and without its website.
const now = "trine2-43b7a105cd07", files = ["icon-192.png","icon-512.png","icon.svg","keep.js","manifest.webmanifest","sans.woff2","serif.woff2","assets/index-CwZ_3hCX.js","assets/index-DBBT49Iw.css","assets/jsQR-ZhjuWf-j.js","assets/link_bg-Dan152WW.wasm","./"];
oninstall = (e) => (skipWaiting(), e.waitUntil(caches.open(now).then((c) => c.addAll(files.map((f) => new Request(f, { cache: "reload" }))))));
onactivate = (e) => e.waitUntil((async () => {
  const all = await caches.keys();
  await Promise.all(all.filter((k) => k !== now).map((k) => caches.delete(k)));
  await clients.claim();
  // The first test page always opened its own old copy. Whoever looks at that one gets this one.
  if (all.some((k) => k.startsWith("trine-")))
    for (const c of await clients.matchAll({ type: "window" })) {
      const to = new URL(c.url);
      to.searchParams.set("test", "2");
      // Not waited for: the new page waits for this worker in its turn.
      c.navigate(to).catch(() => {});
    }
})());
/** The website's page if it comes soon, else the one kept here. */
const newest = async (request) => {
  const late = new Promise((_, no) => setTimeout(no, 2500));
  const fresh = fetch(request.url, { cache: "no-cache" }).then((r) => (r.ok ? r : Promise.reject()));
  return Promise.race([fresh, late]).catch(async () => (await caches.match("./")) ?? fresh);
};
onfetch = (e) => {
  const at = new URL(e.request.url);
  if (e.request.method !== "GET" || at.origin !== location.origin) return;
  e.respondWith(e.request.mode === "navigate" ? newest(e.request) : caches.match(e.request).then((had) => had ?? fetch(e.request)));
};
