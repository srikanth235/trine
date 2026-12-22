import type { Action, Actor, Change, Health, Status, Usage } from "./api";

export const healthWord: Record<Health, { word: string; tone: "ok" | "off" | "warn" }> = {
  healthy: { word: "Healthy", tone: "ok" },
  starting: { word: "Starting", tone: "off" },
  unwell: { word: "Not answering", tone: "warn" },
  down: { word: "Down", tone: "warn" },
  stopped: { word: "Stopped", tone: "off" },
  removed: { word: "Removed", tone: "off" },
};
export const size = (mib: number) => (mib < 1000 ? Math.round(mib) + " MB" : (mib / 1024).toFixed(mib < 10240 ? 1 : 0).replace(".0", "") + " GB");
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
export const list = (names: string[]) => (names.length < 2 ? names.join("") : names.slice(0, -1).join(", ") + " and " + names.at(-1));

/** Shows characters that hide or reorder text, so that a file or a reason reads as it is. */
export const plainly = (text: string) =>
  text.replace(
    /[\u00ad\u034f\u061c\u115f\u1160\u17b4\u17b5\u180b-\u180f\u200b-\u200f\u2028-\u202e\u2060-\u206f\u3164\ufe00-\ufe0f\ufeff\uffa0]|[\u{e0000}-\u{e0fff}]/gu,
    (c) => "⟨U+" + c.codePointAt(0)!.toString(16).toUpperCase().padStart(4, "0") + "⟩",
  );

export const who = (by: Actor) => (by.is === "agent" ? by.name : by.is === "owner" ? "You" : "Trine");

/** The main image's tag in an app file. Only for words in a list, so a rough reading is enough. */
const tagIn = (file: string) => /^\s*image\s*=\s*"[^"@]*:([^":@/]+)/m.exec(file)?.[1];
const verbs: Record<Action["do"], [now: string, doing: string, did: string]> = {
  apply: ["Change", "Changing", "Changed"],
  start: ["Start", "Starting", "Started"],
  stop: ["Stop", "Stopping", "Stopped"],
  restart: ["Restart", "Restarting", "Restarted"],
  set_secret: ["Set a secret of", "Setting a secret of", "Set a secret of"],
  restore: ["Restore", "Restoring", "Restored"],
  remove: ["Remove", "Removing", "Removed"],
  erase: ["Erase", "Erasing", "Erased"],
  backup: ["Back up", "Backing up", "Backed up"],
  restore_box: ["Bring back", "Bringing back", "Brought back"],
  // These are done at once, so only the last is ever seen.
  show_secret: ["Show", "Showing", "Told an agent"],
  show_backup_password: ["Show", "Showing", "Told an agent"],
  kept_backup_password: ["Note", "Noting", "Noted"],
  add_agent: ["Let in", "Letting in", "Let in"],
  remove_agent: ["Shut out", "Shutting out", "Shut out"],
};
/**
 * What a change is, in a few words. `name` is what to call the app. A title comes from the app
 * file, which an agent may have written, so a decision uses the plain name instead.
 */
export function headline(c: Change, name: string) {
  const { action, state } = c;
  let verb = verbs[action.do];
  let rest = "";
  if (action.do === "apply") {
    const [from, to] = [c.before && tagIn(c.before), tagIn(action.file)];
    if (c.before === null) verb = ["Install", "Installing", "Installed"];
    else if (from && to && from !== to) {
      verb = ["Update", "Updating", "Updated"];
      rest = " to " + to;
    }
  }
  if (action.do === "backup" || action.do === "restore_box") name = "every app";
  if (action.do === "show_secret") name = `the secret ${action.secret} of ${action.app}`;
  if (action.do === "show_backup_password") name = "the backup password";
  if (action.do === "kept_backup_password") name = "that you keep the backup password";
  if (action.do === "add_agent" || action.do === "remove_agent") name = "the agent " + action.name;
  if (c.undoes) {
    verb = ["Undo a change to", "Undoing a change to", "Undid a change to"];
    rest = "";
  }
  if (state === "running") return verb[1] + " " + name + rest;
  if (state === "done") return verb[2] + " " + name + rest;
  if (state === "waiting") return verb[0] + " " + name + rest;
  if (state === "rejected") return "Asked to " + verb[0].toLowerCase() + " " + name + rest;
  return "Tried to " + verb[0].toLowerCase() + " " + name + rest;
}
/**
 * What Trine's own sentences call an app. Agents may change a title at will, so it only counts when
 * it spells the name: "Uptime Kuma" for uptime-kuma. Otherwise it could say anything.
 */
export const called = ({ name, title }: { name: string; title: string }) => (title.toLowerCase().replace(/ /g, "-") === name ? title : name);
export function titleOf(app: string | null, status: Status) {
  const found = status.apps.find((a) => a.name === app);
  return found ? called(found) : (app ?? "the server");
}
export const stateWord: Record<Change["state"], string> = {
  waiting: "Waiting for you",
  running: "In progress",
  done: "Done",
  rolled_back: "Didn’t work, put back as it was",
  failed: "Failed",
  rejected: "Rejected",
};
export function outcome(c: Change, status: Status) {
  const text = headline(c, titleOf(c.app, status));
  if (c.state === "rolled_back") return text + ". It didn’t work, so everything is as it was before.";
  if (c.state === "failed" && !c.app) return text + ". It didn’t work. Its steps say why.";
  if (c.state === "failed") return text + ". It didn’t work, and putting things back didn’t either.";
  return text + ".";
}
