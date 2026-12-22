import { createContext, useCallback, useContext, useEffect, useRef, useState, type ReactNode } from "react";
import {
  AuthError,
  api,
  clearSession,
  login,
  whenSignedOut,
  type Point,
  type Settings,
  type Snapshot,
  type VM,
} from "./api";
import { leftOut, list, totalPss } from "./model";
import { ticket } from "./route";

/** Something in flight: a request, or a job the Pi is working through. */
type Work = { label: string; id?: number };
type Console = {
  data: Snapshot;
  /** The last 60 seconds. */
  points: Point[];
  seen: number;
  stale: boolean;
  work: Work | null;
  /** True while changes must wait. The Pi runs one at a time. */
  blocked: boolean;
  notice: string;
  toast: string;
  dialog: ReactNode;
  show: (dialog: ReactNode) => void;
  say: (toast: string) => void;
  warn: (notice: string) => void;
  refresh: () => Promise<void>;
  /** Queues a maintenance job. Rejects if the Pi refuses it. */
  submit: (label: string, job: object, id?: number) => Promise<void>;
  /** Runs a request that answers when it is done. Failures end up in `notice`. */
  run: (label: string, fn: () => Promise<unknown>, id?: number) => Promise<void>;
  signOut: () => void;
};
const Context = createContext<Console | null>(null);
export const useConsole = () => useContext(Context)!;

export type Gate = { state: "connecting" | "signed-out" | "unreachable"; error: string; signIn: (key: string) => void; retry: () => void };

export function Provider({ gate, children }: { gate: (g: Gate) => ReactNode; children: ReactNode }) {
  const [data, setData] = useState<Snapshot | null>(null);
  const [points, setPoints] = useState<Point[]>([]);
  const [seen, setSeen] = useState(0);
  const [stale, setStale] = useState(false);
  const [signedOut, setSignedOut] = useState(false);
  const [signInError, setSignInError] = useState("");
  const [busy, setBusy] = useState<Work | null>(null);
  const [job, setJob] = useState<Work | null>(null);
  const [notice, warn] = useState("");
  const [toast, setToast] = useState("");
  const [dialog, show] = useState<ReactNode>(null);
  const generation = useRef(0);
  const pending = useRef(false);
  const finished = useRef<string | undefined>(undefined);
  const backup = useRef<string | undefined>(undefined);
  const toastTimer = useRef(0);

  const say = useCallback((text: string) => {
    clearTimeout(toastTimer.current);
    setToast(text);
    toastTimer.current = window.setTimeout(() => setToast(""), 4500);
  }, []);
  const leave = useCallback(() => {
    generation.current++;
    pending.current = false;
    finished.current = undefined;
    setData(null);
    setPoints([]);
    setSignedOut(true);
    setBusy(null);
    setJob(null);
    show(null);
    warn("");
    setToast("");
  }, []);
  const accept = useCallback(
    (s: Snapshot) => {
      const time = Date.now();
      setData(s);
      setSeen(time);
      setStale(false);
      setSignedOut(false);
      setPoints((old) => [
        ...old.filter((p) => time - p.time < 60000),
        { time, host: s.total - s.available, workers: totalPss(s.vms) },
      ]);
      if (backup.current === "running" && s.backup?.phase === "complete") {
        const left = leftOut(s);
        if (left.length) warn("The backup finished without " + list(left) + ". Open Backups for details.");
        else say("Backup finished and verified.");
      }
      if (backup.current === "running" && s.backup?.phase === "failed") warn("The backup failed. Open Backups for details.");
      backup.current = s.backup?.phase;
      if (s.working) return;
      setJob(null);
      const key = s.task ? s.task.phase + s.task.at : "";
      if (finished.current !== undefined && finished.current !== key && s.task) {
        if (s.task.phase === "failed") warn(s.task.message);
        else say(s.task.message);
      }
      finished.current = key;
    },
    [say],
  );
  const refresh = useCallback(
    async (force = false) => {
      if (pending.current && !force) return;
      pending.current = true;
      const id = ++generation.current;
      try {
        const s = await api<Snapshot>("state");
        if (id === generation.current) accept(s);
      } catch (e) {
        if (id === generation.current && !(e instanceof AuthError)) setStale(true);
      } finally {
        if (id === generation.current) pending.current = false;
      }
    },
    [accept],
  );
  const signIn = async (credentials: { key: string } | { ticket: string }) => {
    setSignInError("");
    setBusy({ label: "Connecting" });
    try {
      await login(credentials);
      await refresh(true);
    } catch (e) {
      setSignInError((e as Error).message);
      setSignedOut(true);
    } finally {
      setBusy(null);
    }
  };
  useEffect(() => {
    whenSignedOut(leave);
    if (ticket) void signIn({ ticket });
    else void refresh();
  }, []);
  useEffect(() => {
    if (signedOut || busy) return;
    const poll = () => {
      if (!document.hidden) void refresh();
    };
    const timer = setInterval(poll, 2000);
    document.addEventListener("visibilitychange", poll);
    return () => {
      clearInterval(timer);
      document.removeEventListener("visibilitychange", poll);
    };
  }, [signedOut, busy, refresh]);
  useEffect(() => {
    if (!seen || busy) return;
    const timer = setInterval(() => {
      if (!document.hidden && Date.now() - seen > 6500) setStale(true);
    }, 1000);
    return () => clearInterval(timer);
  }, [seen, busy]);

  if (!data)
    return gate({
      state: busy ? "connecting" : signedOut ? "signed-out" : stale ? "unreachable" : "connecting",
      error: signInError,
      signIn: (key) => void signIn({ key }),
      retry: () => {
        setStale(false);
        void refresh(true);
      },
    });

  const work = busy ?? (data.working ? (job ?? { label: "Applying a change", id: data.task?.id ?? undefined }) : null);
  const value: Console = {
    data,
    points,
    seen,
    stale,
    work,
    blocked: !!work || stale || data.backup?.phase === "running",
    notice,
    toast,
    dialog,
    show,
    say,
    warn,
    refresh,
    submit: async (label, body, id) => {
      warn("");
      await api("manage", body);
      setJob({ label, id });
      await refresh(true);
    },
    run: async (label, fn, id) => {
      warn("");
      setBusy({ label, id });
      try {
        await fn();
      } catch (e) {
        if (!(e instanceof AuthError)) warn((e as Error).message);
      } finally {
        await refresh(true);
        setBusy(null);
      }
    },
    signOut: () => {
      void api("logout", {}).then(
        () => {
          clearSession();
          leave();
        },
        (e: Error) => {
          if (!(e instanceof AuthError)) warn(e.message);
        },
      );
    },
  };
  return <Context value={value}>{children}</Context>;
}

/** Config files and shared secrets, read again whenever a job finishes. */
export function useSettings() {
  const { data } = useConsole();
  const [saved, setSaved] = useState<Settings | null>(null);
  const [loaded, setLoaded] = useState("");
  const [error, setError] = useState("");
  const [round, setRound] = useState(0);
  const version = data.working ? "working" : (data.task?.phase ?? "") + (data.task?.at ?? "");
  useEffect(() => {
    if (version === "working") return;
    let current = true;
    api<Settings>("settings").then(
      (s) => {
        if (!current) return;
        setSaved(s);
        setLoaded(version);
        setError("");
      },
      (e: Error) => current && setError(e.message),
    );
    return () => {
      current = false;
    };
  }, [version, round]);
  /** False until `saved` includes the last job. An older revision would be refused. */
  const current = !!saved && loaded === version;
  return { saved, current, error, retry: () => setRound(round + 1) };
}

export function useOperate() {
  const { run } = useConsole();
  const verbs = { start: "Starting ", stop: "Stopping ", restart: "Restarting " };
  return (v: VM, action: keyof typeof verbs) =>
    run(verbs[action] + v.name, () => api("vms/" + v.id + "/" + action, {}, 250000), v.id);
}
