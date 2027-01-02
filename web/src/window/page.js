// Runs first in every page of the app that is open. Its cookies are on the server, and its WebSockets go
// through Trine too, so this stands in for both. It knows nothing that the app may not know.
(() => {
  const me = document.currentScript;
  const read = (text) => new Map(Object.entries(JSON.parse(decodeURIComponent(text))));
  let jar = read(me.dataset.cookies);
  me.remove();

  Object.defineProperty(Document.prototype, "cookie", {
    configurable: true,
    get: () => [...jar].map((pair) => pair.join("=")).join("; "),
    set(line) {
      line = String(line);
      const [, name, value] = /^\s*([^=;]+)=([^;]*)/.exec(line) ?? [];
      if (!name) return;
      const age = /;\s*max-age=(-?\d+)/i.exec(line)?.[1];
      const until = /;\s*expires=([^;]+)/i.exec(line)?.[1];
      if (age ? age <= 0 : until && Date.parse(until) < Date.now()) jar.delete(name.trim());
      else jar.set(name.trim(), value.trim());
      fetch("/_trine/cookie", { method: "POST", body: line, keepalive: true }).catch(() => {});
    },
  });
  // Until there is something to see, Trine says that the app is on its way.
  const seen = (paints) => paints.getEntriesByName("first-contentful-paint").length && top.postMessage({ drawn: true }, "*");
  new PerformanceObserver(seen).observe({ type: "paint", buffered: true });

  const helper = navigator.serviceWorker;
  helper?.addEventListener("message", (e) => {
    if (!e.data?.trineCookies) return;
    jar = read(e.data.trineCookies);
    e.ports[0].postMessage(0);
    e.stopImmediatePropagation();
  });
  helper?.startMessages();
  if (helper) ServiceWorkerContainer.prototype.register = () => Promise.reject(new DOMException("Not inside Trine.", "NotSupportedError"));

  // There is one window. What the app opens beside it opens in it, and other websites in the browser.
  const leaves = (to) => to.origin !== location.origin && /^https?:$/.test(to.protocol);
  const leave = (to) => top.postMessage({ leave: to.href }, "*");
  addEventListener("click", (e) => {
    const link = e.target.closest?.("a[href]");
    if (!link || e.defaultPrevented) return;
    if (leaves(link)) {
      e.preventDefault();
      leave(link);
    } else if (link.target && !link.download) link.target = "_self";
  });
  window.open = (to) => {
    const at = to && new URL(to, location.href);
    if (!at) return null;
    if (leaves(at)) leave(at);
    else location.assign(at);
    return window;
  };

  const Real = window.WebSocket;
  const bytes = (text) => new TextEncoder().encode(text);
  const joined = (a, b) => {
    const all = new Uint8Array(a.length + b.length);
    all.set(a);
    all.set(b, a.length);
    return all;
  };
  const [TEXT, BINARY, CLOSE, PING, PONG] = [1, 2, 8, 9, 10];
  class Socket extends EventTarget {
    static CONNECTING = 0;
    static OPEN = 1;
    static CLOSING = 2;
    static CLOSED = 3;
    CONNECTING = 0;
    OPEN = 1;
    CLOSING = 2;
    CLOSED = 3;
    readyState = 0;
    protocol = "";
    extensions = "";
    binaryType = "blob";
    bufferedAmount = 0;
    onopen = null;
    onmessage = null;
    onerror = null;
    onclose = null;
    #port;
    #had = new Uint8Array();
    #parts = new Uint8Array();
    #kind = 0;
    #sent = Promise.resolve();
    constructor(to, protocols = []) {
      const at = new URL(to, location.href);
      at.protocol = at.protocol.replace("http", "ws");
      if (at.host !== location.host) return new Real(to, protocols);
      super();
      this.url = at.href;
      const { port1, port2 } = new MessageChannel();
      this.#port = port1;
      port1.onmessage = ({ data }) => this.#hear(data);
      const key = btoa(String.fromCharCode(...crypto.getRandomValues(new Uint8Array(16))));
      const headers = [
        ["sec-websocket-version", "13"],
        ["sec-websocket-key", key],
      ];
      const asks = [protocols].flat().join(", ");
      if (asks) headers.push(["sec-websocket-protocol", asks]);
      const ask = { method: "GET", path: at.pathname + at.search, headers, body: null, page: false, socket: true };
      helper.controller.postMessage({ ask }, [port2]);
      // It ends with the page, which doesn't say so by itself.
      addEventListener("pagehide", () => port1.postMessage("stop"));
    }
    #hear({ status, headers, chunk }) {
      if (this.readyState === 3) return;
      if (status === 101) {
        this.protocol = new Headers(headers).get("sec-websocket-protocol") ?? "";
        this.readyState = 1;
        this.#tell(new Event("open"));
      } else if (!chunk) return this.#over(1006);
      else {
        this.#had = joined(this.#had, chunk);
        while (this.#frame());
      }
      if (this.readyState < 3) this.#port.postMessage("more");
    }
    /** Takes one frame off what is there. */
    #frame() {
      const had = this.#had;
      let [size, at] = [had[1] & 127, 2];
      if (size > 125) {
        at = size === 126 ? 4 : 10;
        size = had.subarray(2, at).reduce((size, byte) => size * 256 + byte, 0);
      }
      if (had.length < 2 || had.length < at + size) return false;
      const [first, body] = [had[0], had.slice(at, at + size)];
      this.#had = had.slice(at + size);
      const kind = first & 15;
      if (kind === PING) this.#say(PONG, body);
      else if (kind === CLOSE) {
        if (this.readyState < 2) this.#say(CLOSE, body);
        this.#over(body.length > 1 ? body[0] * 256 + body[1] : 1005, new TextDecoder().decode(body.subarray(2)));
      } else if (kind < PING) {
        // A message can come in parts.
        this.#kind = kind || this.#kind;
        this.#parts = kind ? body : joined(this.#parts, body);
        if (first & 128) this.#give(this.#parts);
      }
      return this.readyState < 3;
    }
    #give(all) {
      const data = this.#kind === TEXT ? new TextDecoder().decode(all) : this.binaryType === "blob" ? new Blob([all]) : all.buffer;
      this.#tell(new MessageEvent("message", { data, origin: new URL(this.url).origin }));
    }
    #tell(event) {
      this["on" + event.type]?.(event);
      this.dispatchEvent(event);
    }
    /** Whatever a browser sends is masked. With zeros it stays as it is. */
    #say(kind, body) {
      const size = body.length;
      const long = size < 126 ? [] : size < 65536 ? [size >> 8, size & 255] : [24, 16, 8, 0].map((by) => (size >>> by) & 255);
      if (long.length === 4) long.unshift(0, 0, 0, 0);
      const head = [128 | kind, 128 | (size < 126 ? size : size < 65536 ? 126 : 127), ...long, 0, 0, 0, 0];
      this.#port.postMessage(joined(new Uint8Array(head), body));
    }
    send(data) {
      if (!this.readyState) throw new DOMException("It isn't open yet.", "InvalidStateError");
      if (this.readyState > 1) return;
      const text = typeof data === "string";
      // The app may go on with what it gave, so this takes a copy.
      const copy = () => new Uint8Array(data.buffer ?? data, data.byteOffset ?? 0, data.byteLength).slice();
      const body = text ? bytes(data) : data instanceof Blob ? data.arrayBuffer() : copy();
      // A blob takes a moment, and what is sent after it comes after it.
      this.#sent = this.#sent.then(async () => this.#say(text ? TEXT : BINARY, new Uint8Array(await body)));
    }
    close(code = 1000, reason = "") {
      if (this.readyState > 1) return;
      const opened = this.readyState;
      this.readyState = 2;
      if (!opened) return this.#over(1006);
      this.#sent = this.#sent.then(() => this.#say(CLOSE, joined(new Uint8Array([code >> 8, code & 255]), bytes(reason))));
    }
    #over(code, reason = "") {
      this.readyState = 3;
      this.#port.postMessage("stop");
      if (code === 1006) this.#tell(new Event("error"));
      this.#tell(new CloseEvent("close", { code, reason, wasClean: code !== 1006 }));
    }
  }
  window.WebSocket = Socket;
})();
