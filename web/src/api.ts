// The same types as crates/core/src/api.rs, as JSON.
export type Actor = { is: "owner" } | { is: "agent"; name: string } | { is: "trine" };
export type Action =
  | { do: "apply"; file: string }
  | { do: "start" | "stop" | "restart" | "remove"; app: string }
  | { do: "erase"; app: string; backup?: boolean }
  | { do: "set_secret"; app: string; secret: string; value?: string }
  | { do: "restore"; app: string; copy: string }
  | { do: "backup" | "restore_box" };
export type State = "waiting" | "running" | "done" | "rolled_back" | "failed" | "rejected";
export type Preview = {
  effects: string[];
  needs_approval: string[];
  undoable: boolean;
  asks: Record<string, string>;
};
export type Change = {
  id: number;
  app: string | null;
  by: Actor;
  action: Action;
  reason: string;
  preview: Preview;
  before: string | null;
  state: State;
  steps: { at: number; text: string }[];
  created: number;
  finished: number | null;
  undoes: number | null;
  undone_by: number | null;
  can_undo: boolean;
  /** The owner got a code for it on their phone. */
  code: boolean;
};
export type Health = "healthy" | "starting" | "unwell" | "down" | "stopped" | "removed";
export type Usage = { total_mib: number; used_mib: number };
export type App = {
  name: string;
  title: string;
  about: string;
  health: Health;
  url: string | null;
  version: string;
  memory: Usage | null;
  disk: Usage | null;
  change: number | null;
};
export type Status = {
  host: string;
  version: string;
  simulated: boolean;
  you: Actor;
  memory: Usage;
  disk: Usage;
  apps: App[];
  waiting: Change[];
  problems: { app: string | null; text: string; since: number }[];
  backup: {
    to: string;
    last_good: number | null;
    next: number | null;
    skipped: Record<string, string>;
    failed: string | null;
    password_saved: boolean;
  } | null;
  runs: Run[];
  notify_failed: string | null;
};
export type Run = {
  id: number;
  started: number;
  ended: number | null;
  app: string | null;
  why: string;
  outcome: string | null;
  words: string | null;
  changes: number[];
};
export type Manifest = {
  name: string;
  title: string;
  about: string;
  website?: string;
  first_use?: string;
  memory: string;
  disk: string;
  cpus: number;
  web?: { port: number };
  network: { outbound?: string[]; provides?: Record<string, number>; uses?: string[] };
  secrets?: Record<string, { generate?: number; about?: string }>;
  services: Record<string, { image: string; data?: string[] }>;
};
export type Copy = { id: string; at: number; change: number | null; version: string; kept: "here" | "backup" };
export type AppDetail = {
  app: App;
  file: string;
  manifest: Manifest;
  services: { name: string; running: boolean; ready: boolean; restarts: number; exit: number | null }[];
  secrets: Record<string, boolean>;
  copies: Copy[];
};
export type LogLine = { at: number; service: string | null; text: string };
export type CatalogEntry = { manifest: Manifest; file: string; installed: boolean };
export type Agent = { name: string; added: number; last_seen: number | null };
/** A user of the server whose agents need no token. */
export type Account = { user: string; uid: number; added: number; last_seen: number | null };
export type Messages = { url: string | null };

/** Every request, with what it answers. */
type Api = {
  status: [{}, Status];
  app: [{ app: string }, AppDetail];
  logs: [{ app: string; lines?: number }, { lines: LogLine[] }];
  catalog: [{}, { apps: CatalogEntry[] }];
  changes: [{ app?: string; before?: number; limit?: number }, { changes: Change[] }];
  change: [{ id: number }, Change];
  preview: [{ action: Action }, Preview];
  propose: [{ action: Action; reason: string }, Change];
  undo: [{ id: number; reason: string }, Change];
  approve: [{ id: number; secrets: Record<string, string> }, Change];
  reject: [{ id: number; reason: string }, unknown];
  reveal: [{ app: string; secret: string }, { value: string }];
  agents: [{}, { agents: Agent[]; accounts: Account[] }];
  remove_account: [{ user: string }, unknown];
  messages: [{}, Messages];
  send_messages: [{ to: "nowhere" | "new" | { url: string } }, Messages];
  add_agent: [{ name: string }, { token: string }];
  remove_agent: [{ name: string }, unknown];
  sign_out: [{}, unknown];
  backup_password: [{}, { value: string }];
  saved_backup_password: [{}, unknown];
  sign_in: [{ password: string }, { token: string }];
  set_up: [{ code: string; password: string }, { token: string }];
};
export type Op = keyof Api;
export type Ask<O extends Op> = Api[O][0];
export type Answer<O extends Op> = Api[O][1];

export class SignedOut extends Error {}
/** Trine itself can't be reached, which says nothing about the request. */
export class Unreachable extends Error {}
export class NotFound extends Error {}

// The token stays in this origin's storage. A cookie would also be sent to the apps.
const key = "trine-session";
export const session = {
  get: () => localStorage.getItem(key),
  set: (token: string) => localStorage.setItem(key, token),
  clear: () => localStorage.removeItem(key),
};
let signedOut = () => {};
export const whenSignedOut = (fn: () => void) => {
  signedOut = fn;
};

const reads: Op[] = ["status", "app", "changes", "change", "agents"];
/** Something else has the app for a moment. Waiting is all there is to do, so do it quietly. */
class Busy extends Error {}
export async function ask<O extends Op>(op: O, body: Ask<O>): Promise<Answer<O>> {
  for (let tries = 1; ; tries++) {
    try {
      return await once(op, body);
    } catch (e) {
      if (!(e instanceof Busy) || tries === 15) throw e;
      await new Promise((again) => setTimeout(again, 1000));
    }
  }
}
async function once<O extends Op>(op: O, body: Ask<O>): Promise<Answer<O>> {
  const token = session.get();
  const reply = await fetch("/api", {
    method: "POST",
    headers: { "Content-Type": "application/json", ...(token ? { Authorization: "Bearer " + token } : {}) },
    body: JSON.stringify({ op, ...body }),
    signal: AbortSignal.timeout(reads.includes(op) ? 10000 : 65000),
  }).catch(() => {
    throw new Unreachable("Trine didn’t answer. Check that your server is on and that you can reach it.");
  });
  const answer = await reply.json().catch(() => null);
  if (reply.ok && answer) return answer;
  const message = answer?.message ?? "Something went wrong. Try again.";
  if (reply.status === 401 && token && op !== "sign_in" && op !== "set_up") {
    session.clear();
    signedOut();
    throw new SignedOut(message);
  }
  if (reply.status === 409) throw new Busy(message);
  if (reply.status === 404) throw new NotFound(message);
  if (!answer || reply.status === 503 || reply.status === 504) throw new Unreachable(message);
  throw Error(message);
}
