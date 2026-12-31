// An iPhone's icon should keep the address it was made from, which a manifest would replace.
if (/iPhone|iPad|iPod/.test(navigator.userAgent) || (/Mac/.test(navigator.userAgent) && navigator.maxTouchPoints > 1)) document.querySelector("link[rel=manifest]")?.remove();
navigator.serviceWorker?.register("sw.js");
