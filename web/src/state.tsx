import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { Unreachable, ask, session, whenSignedOut, type Action, type Answer, type Ask, type Change, type Op, type Status } from "./api";
import { link, go } from "./route";
import { outcome } from "./words";

/** Answers by request, so that a page shows what it knew at once and changes only when they do. */
const known = new Map<string, string>();
const again = new Set<() => void>();
/** Asks for everything on the screen again now. */
export const refresh = () => again.forEach((fn) => fn());

let lastAnswer = 0;
const connection = new Set<(reachable: boolean) => void>();
const report = (reachable: boolean) => {
  if (reachable) lastAnswer = Date.now();
  connection.forEach((fn) => fn(reachable));
};

/** Asks now and every `every` milliseconds while the page is visible. Null asks nothing. */
export function useAsk<O extends Op>(op: O, body: Ask<O> | null, every = 4000) {
  const key = body && op + JSON.stringify(body);
  const [, draw] = useState(0);
  const [failed, setFailed] = useState<{ key: string; error: Error } | null>(null);
  useEffect(() => {
    if (!key) return;
    let current = true;
    let timer = 0;
    let round = 0;
    const load = async () => {
      clearTimeout(timer);
      const mine = ++round;
      try {
        const text = JSON.stringify(await ask(op, body));
        report(true);
        if (!current || mine !== round) return;
        if (known.get(key) !== text) {
          known.set(key, text);
          draw((n) => n + 1);
        }
        setFailed(null);
      } catch (e) {
        if (e instanceof Unreachable) report(false);
        if (!current || mine !== round) return;
        if (!(e instanceof Unreachable)) setFailed({ key, error: e as Error });
      }
      if (session.get()) timer = window.setTimeout(tick, every);
    };
    // A hidden page waits until someone looks at it again.
    const tick = () => {
      if (!document.hidden) void load();
    };
    void load();
    again.add(load);
    document.addEventListener("visibilitychange", tick);
    return () => {
      current = false;
      clearTimeout(timer);
      again.delete(load);
      document.removeEventListener("visibilitychange", tick);
    };
  }, [key, every]);
  const text = key ? known.get(key) : undefined;
  const data = useMemo(() => (text ? (JSON.parse(text) as Answer<O>) : undefined), [text]);
  return { data, error: failed?.key === key ? failed.error : undefined };
}

type Notice = { text: string; href?: string; bad?: boolean };
type Trine = {
  status: Status;
  /** Set while Trine can't be reached: when it last answered. */
  lost: number | null;
  notice: Notice | null;
  setNotice: (notice: Notice | null) => void;
  toast: string;
  say: (text: string) => void;
  dialog: ReactNode;
  show: (dialog: ReactNode) => void;
  /** Proposes a change as the owner. Trine says how it ended. */
  change: (action: Action) => Promise<Change>;
  /** Says how this change ends, wherever the owner is by then. */
  follow: (id: number) => void;
  signOut: () => void;
};
const Context = createContext<Trine | null>(null);
export const useTrine = () => useContext(Context)!;

export type Gate = { is: "connecting" | "signed-out" | "unreachable"; expired: boolean; enter: (token: string) => void };

export function Provider({ gate, children }: { gate: (g: Gate) => ReactNode; children: ReactNode }) {
  const [token, setToken] = useState(session.get);
  const [expired, setExpired] = useState(false);
  const [lost, setLost] = useState<number | null>(null);
  const [notice, setNotice] = useState<Notice | null>(null);
  const [toast, setToast] = useState("");
  const [dialog, show] = useState<ReactNode>(null);
  const [followed, setFollowed] = useState<number[]>([]);
  const timer = useRef(0);
  const { data: status } = useAsk("status", token ? {} : null, followed.length ? 1200 : 4000);

  const say = useCallback((text: string) => {
    clearTimeout(timer.current);
    setToast(text);
    timer.current = window.setTimeout(() => setToast(""), 5000);
  }, []);
  const leave = useCallback((expired: boolean) => {
    known.clear();
    session.clear();
    setToken(null);
    setExpired(expired);
    setFollowed([]);
    setNotice(null);
    setToast("");
    setLost(null);
    show(null);
  }, []);
  useEffect(() => whenSignedOut(() => leave(true)), [leave]);
  useEffect(() => {
    // One lost request is nothing. Two seconds without an answer after it are.
    let grace = 0;
    const hear = (reachable: boolean) => {
      if (reachable) {
        clearTimeout(grace);
        grace = 0;
        setLost(null);
      } else grace ||= window.setTimeout(() => setLost(lastAnswer), 2000);
    };
    connection.add(hear);
    return () => {
      clearTimeout(grace);
      connection.delete(hear);
    };
  }, []);

  if (!status)
    return gate({
      is: !token ? "signed-out" : lost !== null ? "unreachable" : "connecting",
      expired,
      enter: (token) => {
        session.set(token);
        setExpired(false);
        setToken(token);
      },
    });
  const follow = (id: number) => setFollowed((ids) => [...ids.filter((i) => i !== id), id]);
  const value: Trine = {
    status,
    lost,
    notice,
    setNotice,
    toast,
    say,
    dialog,
    show,
    follow,
    change: async (action) => {
      const change = await ask("propose", { action, reason: "From the dashboard." });
      refresh();
      if (change.state === "waiting") go(link("changes", change.id));
      else follow(change.id);
      return change;
    },
    signOut: () => {
      void ask("sign_out", {}).catch(() => {});
      leave(false);
    },
  };
  return (
    <Context value={value}>
      {children}
      {followed.map((id) => (
        <Follow key={id} id={id} done={() => setFollowed((ids) => ids.filter((i) => i !== id))} />
      ))}
    </Context>
  );
}

/** Waits for a change to end and says so. */
function Follow({ id, done }: { id: number; done: () => void }) {
  const { status, say, setNotice } = useTrine();
  const { data: change, error } = useAsk("change", { id }, 1000);
  const over = !!error || (!!change && change.state !== "running" && change.state !== "waiting");
  useEffect(() => {
    if (!over) return;
    if (change) {
      const text = outcome(change, status);
      if (change.state === "done") say(text);
      else if (change.state !== "rejected") setNotice({ text, href: link("changes", id), bad: true });
    }
    refresh();
    done();
  }, [over]);
  return null;
}
