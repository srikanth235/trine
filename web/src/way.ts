import type { Signed } from "./types";

const key = "trine-session";
/**
 * How this page gets to Trine, and what the browser it is in can do. This is the dashboard that Trine
 * serves itself. The page on a connected device is on a website and brings a way of its own: see phone/way.ts.
 */
export const way: Way = {
  onPhone: false,
  opens: true,
  // The token stays in this origin's storage. A cookie would also be sent to the apps.
  session: {
    get: () => localStorage.getItem(key),
    set: (token) => localStorage.setItem(key, token),
    clear: () => localStorage.removeItem(key),
  },
  async ask(request, token, ms) {
    const response = await fetch("/api", {
      method: "POST",
      headers: { "Content-Type": "application/json", ...(token ? { Authorization: "Bearer " + token } : {}) },
      body: request,
      signal: AbortSignal.timeout(ms),
    });
    return { status: response.status, text: await response.text() };
  },
  lost: "Trine didn’t answer. Check that your server is on and that you can reach it.",
  here: () => location.pathname,
  address: (path) => path,
};
export type Way = {
  onPhone: boolean;
  /** Whether apps can be opened from here: at their own address, or inside this page on a connected device. */
  opens: boolean;
  /** Whether the owner is signed in: with a token of its own, or with a word that says so. */
  session: { get: () => string | null; set: (token: string) => void; clear: () => void };
  ask: (request: string, token: string | null, ms: number) => Promise<{ status: number; text: string }>;
  /** What to say when nobody answers. */
  lost: string;
  /** Where in the dashboard this page is, as a path, and a path as its address. */
  here: () => string;
  address: (path: string) => string;
  /** Asks whether this device should stay connected at all. Only a connected one can leave. */
  leave?: () => void;
  /** Gets ready to have the owner agree to one change with their finger. Only a connected device has that. */
  signer?: (id: number, digest: string) => Promise<() => Promise<Signed>>;
};
