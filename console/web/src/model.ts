import type { AppName, Release, Snapshot, VM } from "./api";

export const mib = (n: number) =>
  n >= 1024 ? (n / 1024).toFixed(1).replace(".0", "") + " GiB" : Math.round(n) + " MiB";
export const kib = (n: number | null) => (n === null ? "–" : mib(n / 1024));
export const bytes = (n: number | null) => (n === null ? "–" : mib(n / 1048576));
export const when = (ms: number) => {
  const d = new Date(ms);
  const day = d.toLocaleDateString("en-GB", { weekday: "short", day: "numeric", month: "short" });
  return day.replace(",", "") + ", " + clock(ms);
};
export const clock = (ms: number) =>
  new Date(ms).toLocaleTimeString("en-GB", { hour: "2-digit", minute: "2-digit" });
export const plural = (n: number, word: string) => n + " " + word + (n === 1 ? "" : "s");

export const SLOTS = 16;
/** MiB that Trine leaves free on the Pi when it starts an app. */
export const RESERVE = 512;
/** Smallest cap the Pi accepts for apps that need more than their guest RAM. */
const floors: Partial<Record<AppName, number>> = { Miniflux: 448, OpenCode: 768 };
export const MAX_CAP = 1536;
export const minCap = (v: VM) => Math.max(v.assigned + 32, floors[v.app] ?? 0);

type About = {
  profile: string;
  line: string;
  about: string;
  licence: string;
  reach: string;
  internet: string;
};
export const about: Record<AppName, About> = {
  Zola: {
    profile: "zola",
    line: "Static sites, one microVM each",
    about:
      "A static website in its own microVM, with one CPU, its own disk and no access to your network or your other apps. Install it as many times as you like.",
    licence: "EUPL-1.2",
    reach: "Nothing",
    internet: "None",
  },
  Forgejo: {
    profile: "forgejo",
    line: "Git, issues and pull requests",
    about: "Git hosting with issues and pull requests. It can send mail through Local mail if you allow it.",
    licence: "GPL-3.0",
    reach: "Local mail, if you allow it",
    internet: "None",
  },
  Stalwart: {
    profile: "stalwart",
    line: "Mail server for this box",
    about: "Mail that stays on your Pi. It only receives from connections you approve.",
    licence: "AGPL-3.0",
    reach: "Nothing. It only receives",
    internet: "None",
  },
  Miniflux: {
    profile: "miniflux",
    line: "Feed reader with PostgreSQL inside",
    about: "A fast, plain feed reader with its own PostgreSQL.",
    licence: "Apache-2.0",
    reach: "Public feeds over HTTPS",
    internet: "Public feeds over HTTPS",
  },
  OpenCode: {
    profile: "opencode",
    line: "Coding agent in an isolated microVM",
    about: "A coding agent with its own terminal, workspace disk and provider keys, kept away from everything else.",
    licence: "MIT",
    reach: "AI providers over HTTPS",
    internet: "AI providers over HTTPS",
  },
};
export const appNames = Object.keys(about) as AppName[];

/** Where the app opens in a new tab. Local mail opens in the console instead. */
export const address = (v: VM) =>
  ({
    Zola: "/api/vms/" + v.id + "/site",
    Forgejo: "http://localhost:4181/",
    Miniflux: "http://127.0.0.1:18086/",
    OpenCode: "http://127.0.0.1:14096/",
    Stalwart: "",
  })[v.app];

export const live = (v: VM) => !!v.pid;
export type Health = { word: string; tone: "ok" | "warn" | "off" };
export function health(v: VM): Health {
  if (v.state === "active") return v.healthy ? { word: "Healthy", tone: "ok" } : { word: "No response", tone: "warn" };
  if (v.state === "inactive") return { word: "Stopped", tone: "off" };
  if (v.state === "activating") return { word: "Starting", tone: "warn" };
  if (v.state === "deactivating") return { word: "Stopping", tone: "off" };
  if (v.result === "oom-kill") return { word: "Out of memory", tone: "warn" };
  return { word: v.state === "failed" ? "Failed" : v.state, tone: "warn" };
}

export const installed = (d: Snapshot) => d.vms.filter((v) => !v.policy?.archived);
export const removed = (d: Snapshot) => d.vms.filter((v) => v.policy?.archived);
/** Names of the apps the last finished backup skipped. */
export const leftOut = (d: Snapshot) =>
  d.backup?.phase !== "complete" ? [] : d.vms.filter((v) => d.backup!.skipped?.includes(v.id)).map((v) => v.name);
export const list = (names: string[]) => (names.length < 2 ? names.join() : names.slice(0, -1).join(", ") + " and " + names.at(-1));
export const copiesOf = (d: Snapshot, v: VM) => (d.snapshots ?? []).filter((s) => s.apps.includes(v.id));

/** Releases of this app, oldest first, always including the one it runs. */
export function releases(d: Snapshot, v: VM): Release[] {
  if (!v.policy) return [];
  const all = (d.catalog ?? []).filter((r) => r.profile === v.policy!.profile);
  return all.some((r) => r.image_sha256 === v.policy!.image_sha256) ? all : [v.policy, ...all];
}
export function isNewer(d: Snapshot, v: VM, r: Release) {
  const all = releases(d, v);
  const at = (image?: string) => all.findIndex((x) => x.image_sha256 === image);
  return at(r.image_sha256) > at(v.policy?.image_sha256);
}
export const updateFor = (d: Snapshot, v: VM) => {
  const newest = releases(d, v).at(-1);
  return newest && isNewer(d, v, newest) ? newest : undefined;
};
/** A rebuilt image can carry the same version number. */
export const change = (from: Release, to: Release) =>
  from.version === to.version ? to.version + ", rebuilt" : from.version + " to " + to.version;
export const packageOf = (d: Snapshot, app: AppName) =>
  (d.catalog ?? []).filter((r) => r.profile === about[app].profile && r.packaged).at(-1);

/** Git and Local mail can't be changed while the mail connection between them is open. */
export const tied = (d: Snapshot, v: VM) => !!d.network?.enabled && (v.id === 3 || v.id === 4);
/** Apps that take environment variables and shared secrets. */
export const configurable = (v: VM) => !!v.policy?.packaged && !v.policy.archived && v.app !== "Zola";

export const promised = (d: Snapshot) =>
  d.vms.reduce((n, v) => n + (v.policy?.autostart ? v.policy.limit_mib : 0), 0);
export const headroom = (d: Snapshot) =>
  Math.max(0, Math.min(d.budget - promised(d), Math.floor(d.available / 1024) - RESERVE));
/** 25% above the peak, in steps of 32 MiB. */
export function suggestedCap(v: VM) {
  if (!v.cgroup) return null;
  const peak = Math.ceil((v.cgroup.peak ?? v.cgroup.current) / 1048576);
  return Math.ceil(Math.max(peak * 1.25, minCap(v)) / 32) * 32;
}
/** Total PSS in KiB, or null while a running worker has no reading. */
export const totalPss = (vms: VM[]) =>
  vms.some((v) => live(v) && v.pss === null) ? null : vms.reduce((n, v) => n + (v.pss ?? 0), 0);

const verbs: Record<string, [string, string]> = {
  create: ["was added", "couldn’t be added"],
  start: ["started", "didn’t start"],
  stop: ["stopped", "didn’t stop"],
  restart: ["restarted", "didn’t restart"],
  install: ["was installed", "couldn’t be installed"],
  clone: ["was cloned from another site", "couldn’t be cloned"],
  configure: ["has new settings", "kept its old settings"],
  environment: ["has new variables", "kept its old variables"],
  files: ["has new config files", "kept its old config files"],
  grant: ["was given a shared secret", "wasn’t given the shared secret"],
  revoke: ["lost a shared secret", "kept its shared secret"],
  secrets: ["were changed", "weren’t changed"],
  archive: ["was removed, disk kept", "couldn’t be removed"],
  reattach: ["was reattached", "couldn’t be reattached"],
  update: ["changed version", "stayed on its version"],
  restore: ["was restored from a copy", "couldn’t be restored"],
  undo: ["had its last restore undone", "couldn’t undo its last restore"],
  connect: ["can now send mail", "couldn’t open its mail connection"],
  disconnect: ["can no longer send mail", "couldn’t close its mail connection cleanly"],
  rotate: ["has a new mail credential", "couldn’t rotate its mail credential"],
  probe: ["passed its mail connection test", "failed its mail connection test"],
  backup: ["were backed up", "stopped the backup"],
  copy: ["was copied", "was left out of the backup"],
  change: ["changed", "had a change interrupted"],
};
export function describe(e: Snapshot["events"][number]) {
  const ok = e.result === "ok";
  const who =
    e.name ??
    (e.action === "backup" ? (ok ? "Apps" : "An app") : e.action === "secrets" ? "Shared secrets" : "An app");
  return { ok, who, what: verbs[e.action]?.[ok ? 0 : 1] ?? e.action + (ok ? "" : " failed") };
}
