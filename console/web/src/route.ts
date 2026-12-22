import { useSyncExternalStore } from "react";

export const pages = ["store", "apps", "backups", "access", "box", "activity"] as const;
export type Page = (typeof pages)[number];
export type Route = { page: Page; id: string; tab: string };

// Trine.command opens the console with a 64-digit sign-in ticket after the hash. Routes start with #/.
const opened = /^#([a-f0-9]{64})$/.exec(location.hash);
export const ticket = opened?.[1];
if (ticket) history.replaceState(null, "", "/");

const listen = (fn: () => void) => {
  addEventListener("hashchange", fn);
  return () => removeEventListener("hashchange", fn);
};
export const link = (page: Page, id: string | number = "", tab = "") =>
  "#/" + [page, id, tab].filter(Boolean).join("/");
export const go = (page: Page, id?: string | number, tab?: string) => {
  location.hash = link(page, id, tab);
};
export function useRoute(): Route {
  const hash = useSyncExternalStore(listen, () => location.hash);
  const [page, id = "", tab = ""] = hash.replace(/^#\//, "").split("/");
  return { page: pages.find((p) => p === page) ?? "apps", id, tab };
}
