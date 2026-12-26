import { useSyncExternalStore } from "react";

export const link = (...parts: (string | number)[]) => "/" + parts.filter((p) => p !== "").join("/");

const moved = new Set<() => void>();
const listen = (fn: () => void) => {
  moved.add(fn);
  return () => void moved.delete(fn);
};
const tell = () => moved.forEach((fn) => fn());
addEventListener("popstate", tell);

export function go(path: string) {
  if (path === location.pathname) return;
  history.pushState(null, "", path);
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
  const path = useSyncExternalStore(listen, () => location.pathname);
  return path.split("/").filter(Boolean);
}
