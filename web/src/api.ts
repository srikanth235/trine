import type { Code, Reply, Request } from "./types";
import { way } from "./way";
export type * from "./types";

/** What an answer calls itself. */
type Kind = Reply["reply"];
export type Answer<K extends Kind> = Extract<Reply, { reply: K }>;
/** Requests that only look have an answer of the same name. */
export type Look = Request["op"] & Kind;
export type Body<L extends Look> = Omit<Extract<Request, { op: L }>, "op">;

export class SignedOut extends Error {}
/** Trine itself can't be reached, which says nothing about the request. */
export class Unreachable extends Error {}
export class NotFound extends Error {}
/** Trine's no, and which kind of no, for a page that can do something about it. */
export class Refused extends Error {
  constructor(
    message: string,
    readonly code?: Code,
  ) {
    super(message);
  }
}
/** Something else has the app for a moment. Waiting is all there is to do, so do it quietly. */
class Busy extends Error {}

/** Called when Trine signs the owner out, and after each request with whether Trine answered. */
export const on = { signedOut: () => {}, answer: (_reached: boolean) => {} };

// These may wait for an image's registry.
const slow: Request["op"][] = ["preview", "propose", "approve"];
export async function ask<K extends Kind>(kind: K, request: Request): Promise<Answer<K>> {
  for (let tries = 1; ; tries++) {
    try {
      return await once(kind, request);
    } catch (e) {
      if (!(e instanceof Busy) || tries === 15) throw e;
      await new Promise((again) => setTimeout(again, 1000));
    }
  }
}
async function once<K extends Kind>(kind: K, request: Request): Promise<Answer<K>> {
  const token = request.op === "sign_in" || request.op === "set_up" ? null : way.session.get();
  const lost = (message: string) => {
    on.answer(false);
    return new Unreachable(message);
  };
  const response = await way.ask(JSON.stringify(request), token, slow.includes(request.op) ? 65000 : 15000).catch(() => {
    throw lost(way.lost);
  });
  const reply = read(response.text);
  const message = reply?.reply === "error" ? reply.message : "Something went wrong. Load this page again.";
  if (!reply || response.status === 503 || response.status === 504) throw lost(message);
  on.answer(true);
  if (reply.reply === kind) return reply as Answer<K>;
  if (response.status === 401 && token) {
    way.session.clear();
    on.signedOut();
    throw new SignedOut(message);
  }
  if (response.status === 409) throw new Busy(message);
  if (response.status === 404) throw new NotFound(message);
  throw new Refused(message, reply.reply === "error" ? reply.code : undefined);
}
function read(text: string): Reply | null {
  try {
    return JSON.parse(text);
  } catch {
    return null;
  }
}
