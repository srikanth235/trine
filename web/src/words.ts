import type { Actor, Change, Health, Manifest, SharedFolder, Status, Usage } from "./api";

export const healthWord: Record<Health, { word: string; tone: "ok" | "off" | "warn" }> = {
  healthy: { word: "Healthy", tone: "ok" },
  starting: { word: "Starting", tone: "off" },
  unwell: { word: "Not answering", tone: "warn" },
  down: { word: "Down", tone: "warn" },
  stopped: { word: "Stopped", tone: "off" },
  removed: { word: "Removed", tone: "off" },
};
export function size(mib: number) {
  if (mib < 1000) return Math.round(mib) + " MB";
  const [n, unit] = mib < 1000 * 1024 ? [mib / 1024, " GB"] : [mib / 1048576, " TB"];
  return n.toFixed(n < 10 ? 1 : 0).replace(".0", "") + unit;
}
export const share = (u: Usage) => (u.total_mib ? Math.min(100, Math.round((u.used_mib * 100) / u.total_mib)) : 0);
/** `512M` and `2G`, as an app file writes them. */
export const written = (text: string) => text.replace(/M$/, " MB").replace(/G$/, " GB");

const clock = (d: Date) => d.toLocaleTimeString("en-GB", { hour: "2-digit", minute: "2-digit" });
/** A moment as a person would say it. Takes Unix seconds. */
export function when(at: number) {
  const d = new Date(at * 1000);
  const now = new Date();
  const minutes = Math.round((now.getTime() - d.getTime()) / 60000);
  if (minutes >= 0 && minutes < 1) return "just now";
  if (minutes > 0 && minutes < 60) return minutes + " min ago";
  const days = Math.round((new Date(now).setHours(0, 0, 0, 0) - new Date(d).setHours(0, 0, 0, 0)) / 86400000);
  const day =
    { [-1]: "tomorrow", 0: "today", 1: "yesterday" }[days] ??
    d.toLocaleDateString("en-GB", { day: "numeric", month: "short", ...(d.getFullYear() === now.getFullYear() ? {} : { year: "numeric" }) });
  return day + " at " + clock(d);
}
export const capital = (text: string) => text.charAt(0).toUpperCase() + text.slice(1);
export const count = (n: number, one: string, many = one + "s") =>
  (n === 1 ? "one" : n < 10 ? ["no", "", "two", "three", "four", "five", "six", "seven", "eight", "nine"][n] : String(n)) + " " + (n === 1 ? one : many);
/** A name as Trine writes them: `Sam Lee` is `sam-lee`. */
export const nameFrom = (text: string) =>
  text
    .normalize("NFD")
    .replace(/\p{M}/gu, "")
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^[-0-9]+|-+$/g, "")
    .slice(0, 32);
export const list = (names: string[]) => (names.length < 2 ? names.join("") : names.slice(0, -1).join(", ") + " and " + names.at(-1));

/** Shows characters that hide or reorder text, so that a file or a reason reads as it is. */
export const plainly = (text: string) =>
  text.replace(
    /[\u00ad\u034f\u061c\u115f\u1160\u17b4\u17b5\u180b-\u180f\u200b-\u200f\u2028-\u202e\u2060-\u206f\u3164\ufe00-\ufe0f\ufeff\uffa0]|[\u{e0000}-\u{e0fff}]/gu,
    (c) => "⟨U+" + c.codePointAt(0)!.toString(16).toUpperCase().padStart(4, "0") + "⟩",
  );

/** A connected device of the owner's. Trine calls them `device` and `device-2` itself, where the owner chose no name.
    A name that says what it is stands for itself, as in the engine's own sentences. */
export const yourPhone = (name: string) =>
  /^(device|phone|tablet|laptop|desktop|computer)[-\d]*$/.test(name) ? "your " + name.replaceAll("-", " ") : "your device " + name;
export const who = (by: Actor) => (by.is === "agent" ? by.name : by.is === "owner" ? "You" : "Trine");

const FOLDER = "folder:";
/** The name of a shared folder, which can stand where an app's name does. */
export const folderName = (app: string | null) => (app?.startsWith(FOLDER) ? app.slice(FOLDER.length) : null);
export function titleOf(app: string | null, status: Status) {
  const folder = folderName(app);
  if (folder) return "the shared folder " + folder;
  return status.apps.find((a) => a.name === app)?.called ?? app ?? "the server";
}
/** What an app has to do with beside its own data, for the facts about it. `atHome` is where devices find it, once it is here. */
export function outside({ network: { outbound = [], uses = [] }, home = {}, folders = {} }: Manifest, atHome?: string | null) {
  const reach = [
    ...outbound.map((to) => (to === "https" ? "any website" : to)),
    ...uses.map((what) => what + " from another app"),
    ...(home.reach ?? []).map((device) => device + " at home"),
  ];
  const shared = Object.entries(folders).map(
    ([name, { from, write }]) => name + (from ? " on a drive" : "") + (write ? ", which it may change" : ", only to read"),
  );
  const answers = home.answer?.map((port) => port.replace(/:\d+/, "").replace("/udp", " (UDP)")) ?? [];
  return [
    ["May reach", reach.length ? list(reach) : "Nothing outside itself"],
    ...(answers.length ? [["Answers at home", capital(atHome ?? "on port " + list(answers))]] : []),
    ...(shared.length ? [["Shared folders", shared.join("; ")]] : []),
  ] as [string, string][];
}
/** Who has a folder, and how full it is. */
export function aboutFolder({ apps, size_mib, used_mib }: SharedFolder, status: Status) {
  const may = Object.entries(apps).map(([app, write]) => ({ app: titleOf(app, status), write }));
  const who = (write: boolean) => list(may.filter((m) => m.write === write).map((m) => m.app));
  const [change, read] = [who(true), who(false)];
  const users = [change && change + " may change it", read && read + " may read it"].filter(Boolean).join(", ") || "No app has it";
  return (used_mib === null ? size(size_mib) : size(used_mib) + " of " + size(size_mib)) + ". " + users + ".";
}
export const stateWord: Record<Change["state"], string> = {
  waiting: "Waiting for you",
  running: "In progress",
  done: "Done",
  rolled_back: "Didn’t work, put back as it was",
  failed: "Failed",
  rejected: "Rejected",
};
export function outcome(c: Change) {
  const text = c.title;
  if (c.state === "rolled_back") return text + ". It didn’t work, so everything is as it was before.";
  if (c.state === "failed" && (!c.app || folderName(c.app))) return text + ". It didn’t work. Its steps say why.";
  if (c.state === "failed") return text + ". It didn’t work, and putting things back didn’t either.";
  return text + ".";
}
