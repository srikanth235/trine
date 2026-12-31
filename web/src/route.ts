import { useSyncExternalStore } from "react";
import { way } from "./way";

export const link = (...parts: (string | number)[]) => "/" + parts.filter((p) => p !== "").join("/");

const moved = new Set<() => void>();
const listen = (fn: () => void) => {
  moved.add(fn);
  return () => void moved.delete(fn);
};
const tell = () => moved.forEach((fn) => fn());
addEventListener("popstate", tell);
// Another link to this page, opened from a chat.
addEventListener("hashchange", tell);

export function go(path: string) {
  if (path === way.here()) return;
  history.pushState(null, "", way.address(path));
  tell();
}
// Links are ordinary links, so they open in a new tab when asked to. A plain click stays on the page.
addEventListener("click", (e) => {
  const a = (e.target as Element).closest?.("a");
  if (!a || a.target || a.origin !== location.origin || a.hash || e.defaultPrevented) return;
  if (e.button || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
  e.preventDefault();
  go(a.pathname);
});

/** The address as its parts: `/apps/git/logs` is `["apps", "git", "logs"]`. */
export function useRoute(): string[] {
  const path = useSyncExternalStore(listen, way.here);
  return path.split("/").filter(Boolean);
}
