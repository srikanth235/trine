export type AppName = "Zola" | "Forgejo" | "Stalwart" | "Miniflux" | "OpenCode";
export type Release = {
  profile: string;
  version: string;
  packaged: boolean;
  image_sha256: string;
  guest_mib: number;
  limit_mib: number;
  disk_mib: number;
};
export type Policy = Release & {
  archived?: boolean;
  weight?: number;
  autostart: boolean;
  restart: boolean;
  backup: boolean;
};
export type VM = {
  id: number;
  name: string;
  app: AppName;
  /** Null for a blank microVM, which Trine doesn't manage. */
  policy: Policy | null;
  state: string;
  result: string | null;
  healthy: boolean;
  paused: boolean;
  undo: boolean;
  restarts: number | null;
  assigned: number;
  pid: number | null;
  /** KiB. */
  pss: number | null;
  /** Bytes. */
  cgroup: { current: number; peak: number | null; max: string; swapMax: string | null } | null;
};
export type Task = { phase: string; message: string; at: number; kind?: string; id?: number | null };
export type Network = {
  enabled: boolean;
  forward: string;
  reverse: string;
  generation: number;
  tested: number;
};
export type Point = { time: number; host: number; workers: number | null };
export type Copy = { id: string; time: string; apps: number[]; controller: boolean };
export type Snapshot = {
  vms: VM[];
  history: Point[];
  working: boolean;
  task: Task | null;
  network: Network | null;
  snapshots: Copy[] | null;
  catalog: Release[] | null;
  schedule: { daily: string; keep: number; reserve_mib: number };
  backup: null | {
    phase: string;
    last?: number;
    bytes?: number;
    sets?: number;
    slot?: number | null;
    count?: number;
    total?: number;
    /** Apps the last run left out. */
    skipped?: number[];
  };
  events: { name: string | null; action: string; result: string; at: number }[];
  /** MiB that apps starting at boot may be promised together. */
  budget: number;
  /** KiB. */
  total: number;
  available: number;
  temp: number | null;
};
export type Settings = {
  revision: number;
  files: Record<string, string>;
  secrets: { name: string; grants: Record<number, string> }[];
};

export class AuthError extends Error {}
let onSignedOut = () => {};
export const whenSignedOut = (fn: () => void) => {
  onSignedOut = fn;
};

// The token stays in this origin's storage. A cookie would reach every port on 127.0.0.1.
const store = "trine-session";
export const clearSession = () => localStorage.removeItem(store);

/** `wait` is in milliseconds. Starting and stopping an app can take minutes. */
export async function api<T = unknown>(path: string, body?: object, wait = 65000): Promise<T> {
  const headers: Record<string, string> = { "X-Trine-Session": localStorage.getItem(store) ?? "" };
  if (body) Object.assign(headers, { "Content-Type": "application/json", "X-Trine": "1" });
  const reply = await fetch("/api/" + path, {
    signal: AbortSignal.timeout(wait),
    headers,
    ...(body ? { method: "POST", body: JSON.stringify(body) } : {}),
  }).catch(() => {
    throw Error("The Pi didn’t answer. Check your SSH tunnel.");
  });
  if (reply.ok) return reply.json();
  const message = (await reply.json().catch(() => ({}))).error;
  if (reply.status === 401) {
    clearSession();
    if (path !== "login") onSignedOut();
    throw new AuthError(message);
  }
  throw Error(message || "The request failed. Check your SSH tunnel.");
}
export async function login(credentials: { key: string } | { ticket: string }) {
  const { session } = await api<{ session: string }>("login", credentials);
  localStorage.setItem(store, session);
}
