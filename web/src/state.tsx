import { createContext, useCallback, useContext, useEffect, useRef, useState, type ReactNode } from "react";
import { Unreachable, ask, on, type Action, type Answer, type Body, type Change, type Look, type Request, type Status } from "./api";
import { link, go } from "./route";
import { way } from "./way";
import { outcome } from "./words";

/** Answers by request, so that a page shows what it knew at once and changes only when they do. */
const known = new Map<string, { text: string; answer: unknown; asked: number }>();
let asks = 0;
const again = new Set<() => Promise<void>>();
/** Asks for everything on the screen again now. */
export const refresh = async () => void (await Promise.all([...again].map((load) => load())));

/** Asks now and at each `refresh`, which comes with every news. `every` is for what makes no news. */
export function useAsk<L extends Look>(look: L, body: Body<L> | null, every = 0) {
  const key = body && look + JSON.stringify(body);
  const [, draw] = useState(0);
  const [failed, setFailed] = useState<{ key: string; error: Error } | null>(null);
  // Others on the page may ask the same. Each compares with what it shows itself, or only the first to
  // hear something new would show it.
  const drawn = useRef<string>(undefined);
  drawn.current = key ? known.get(key)?.text : undefined;
  useEffect(() => {
    if (!key) return;
    let shown = 0;
    const load = async () => {
      const mine = ++asks;
      let error: Error | null = null;
      try {
        const answer = await ask(look, { op: look, ...body } as unknown as Request);
        const text = JSON.stringify(answer);
        if (mine < shown) return;
        const had = known.get(key);
        if (!had || mine > had.asked) known.set(key, had?.text === text ? { ...had, asked: mine } : { text, answer, asked: mine });
        if (known.get(key)!.text !== drawn.current) draw((n) => n + 1);
      } catch (e) {
        if (e instanceof Unreachable) return;
        error = e as Error;
      }
      if (mine < shown) return;
      shown = mine;
      setFailed(error && { key, error });
    };
    void load();
    again.add(load);
    const timer = every && setInterval(() => document.hidden || load(), every);
    return () => {
      shown = Infinity;
      clearInterval(timer);
      again.delete(load);
    };
  }, [key, every]);
  return { data: key ? (known.get(key)?.answer as Answer<L> | undefined) : undefined, error: failed?.key === key ? failed.error : undefined };
}
/** Refreshes the page as soon as anything is different, for as long as someone looks at it. */
function useNews(token: string | null) {
  useEffect(() => {
    if (!token) return;
    let here = true;
    const seen = () => new Promise((go) => document.addEventListener("visibilitychange", go, { once: true }));
    const watch = async () => {
      // After a while without news the answer is the same number. That is when to look at the memory.
      for (let since = 0; here; ) {
        if (document.hidden) {
          await seen();
          since = 0;
          continue;
        }
        try {
          since = (await ask("news", { op: "news", since })).since;
          if (here) await refresh();
        } catch {
          since = 0;
          await new Promise((go) => setTimeout(go, 1000));
        }
      }
    };
    void watch();
    return () => {
      here = false;
    };
  }, [token]);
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
  /** Makes a change as the owner. Trine says how it ended. */
  change: (action: Action, secrets?: Record<string, string>) => Promise<Change>;
  /** Says how this change ends, wherever the owner is by then. */
  follow: (id: number) => void;
  signOut: () => void;
};
const Context = createContext<Trine | null>(null);
export const useTrine = () => useContext(Context)!;

export type Gate = { is: "connecting" | "signed-out" | "unreachable"; expired: boolean; enter: (token: string) => void };

export function Provider({ gate, children }: { gate: (g: Gate) => ReactNode; children: ReactNode }) {
  const [token, setToken] = useState(way.session.get);
  const [expired, setExpired] = useState(false);
  const [lost, setLost] = useState<number | null>(null);
  const [notice, setNotice] = useState<Notice | null>(null);
  const [toast, setToast] = useState("");
  const [dialog, show] = useState<ReactNode>(null);
  const [followed, setFollowed] = useState<number[]>([]);
  const timer = useRef(0);
  const { data: status } = useAsk("status", token ? {} : null);
  useNews(token);
  // "5 min ago" is only true for a minute.
  const [, draw] = useState(0);
  useEffect(() => {
    const timer = setInterval(() => draw((n) => n + 1), 30000);
    return () => clearInterval(timer);
  }, []);

  const say = useCallback((text: string) => {
    clearTimeout(timer.current);
    setToast(text);
    timer.current = window.setTimeout(() => setToast(""), 5000);
  }, []);
  const leave = useCallback((expired: boolean) => {
    known.clear();
    way.session.clear();
    setToken(null);
    setExpired(expired);
    setFollowed([]);
    setNotice(null);
    setToast("");
    setLost(null);
    show(null);
  }, []);
  useEffect(() => {
    // One lost request is nothing. Two seconds without an answer after it are.
    let [grace, last] = [0, 0];
    on.signedOut = () => leave(true);
    on.answer = (reached) => {
      if (reached) {
        clearTimeout(grace);
        grace = 0;
        last = Date.now();
        setLost(null);
      } else grace ||= window.setTimeout(() => setLost(last), 2000);
    };
    return () => clearTimeout(grace);
  }, [leave]);

  if (!status)
    return gate({
      is: !token ? "signed-out" : lost !== null ? "unreachable" : "connecting",
      expired,
      enter: (token) => {
        way.session.set(token);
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
    change: async (action, secrets = {}) => {
      const change = await ask("change", { op: "propose", action, reason: "From the dashboard.", secrets });
      void refresh();
      if (change.state === "waiting") go(link("changes", change.id));
      // The page shows what there is to see, which says it better than the change's name.
      else if (!change.told) follow(change.id);
      return change;
    },
    signOut: () => {
      void ask("done", { op: "sign_out" }).catch(() => {});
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
  const { say, setNotice } = useTrine();
  const { data: change, error } = useAsk("change", { id });
  const over = !!error || (!!change && change.state !== "running" && change.state !== "waiting");
  useEffect(() => {
    if (!over) return;
    if (change) {
      const text = outcome(change);
      if (change.state === "done") say(text);
      else if (change.state !== "rejected") setNotice({ text, href: link("changes", id), bad: true });
    }
    done();
  }, [over]);
  return null;
}
