import { useEffect, useState } from "react";
import { ask } from "../api";
import { wall } from "../art";
import { go, useRoute } from "../route";
import { refresh, type Gate } from "../state";
import { Button, Field, Input, Mark, Problem, Shapes } from "../ui";

// The installer prints /set-up#CODE. What comes after # stays in the browser.
const code = location.pathname === "/set-up" ? decodeURIComponent(location.hash.slice(1)) : "";
if (code) history.replaceState(null, "", "/set-up");

/** Everything before the dashboard: signing in, setting up, and waiting for the server. */
export function Enter({ gate }: { gate: Gate }) {
  const [page] = useRoute();
  const setUp = page === "set-up" && gate.is === "signed-out";
  const title =
    gate.is === "unreachable" ? "Trine isn’t answering" : gate.is === "connecting" ? "One moment…" : setUp ? "Welcome to Trine" : "Sign in to Trine";
  useEffect(() => {
    document.title = title === "Sign in to Trine" ? title : title + " · Trine";
  }, [title]);
  return (
    <main className="sign-in">
      <div className="wall" aria-hidden>
        <div>
          {wall.map((look, i) => (
            <svg key={i} className="app-icon" viewBox="0 0 100 100" style={{ backgroundColor: look.tile }}>
              <Shapes look={look} />
            </svg>
          ))}
        </div>
      </div>
      <section>
        <Mark />
        <h1>{title}</h1>
        {gate.is === "unreachable" && (
          <>
            <p>Check that your server is on and that you can reach it. This page keeps trying.</p>
            <div>
              <Button kind="primary" onClick={refresh}>
                Try again
              </Button>
            </div>
          </>
        )}
        {gate.is === "signed-out" && (setUp ? <SetUp enter={gate.enter} /> : <SignIn gate={gate} />)}
      </section>
    </main>
  );
}
function SignIn({ gate }: { gate: Gate }) {
  const [password, setPassword] = useState("");
  const { send, sending, error } = useSend();
  return (
    <>
      {gate.expired && <p role="status">You were signed out. Sign in to carry on.</p>}
      <form
        onSubmit={send(async () => {
          gate.enter((await ask("token", { op: "sign_in", password })).token);
        })}
      >
        <input hidden readOnly autoComplete="username" value="owner" />
        <Field label="Password">
          <Input autoFocus required type="password" autoComplete="current-password" value={password} onChange={(e) => setPassword(e.target.value)} />
        </Field>
        <Problem>{error}</Problem>
        <Button type="submit" kind="primary" disabled={sending}>
          Sign in
        </Button>
      </form>
      <p className="small">
        New here? <a href="/set-up">Set up this server</a>. If you forgot the password, run <code>sudo trine setup-code</code> on the server, then set it up
        again.
      </p>
    </>
  );
}
function SetUp({ enter }: { enter: (token: string) => void }) {
  const [typed, setTyped] = useState(code);
  const [password, setPassword] = useState("");
  const { send, sending, error } = useSend();
  return (
    <>
      <p>Choose the password that only you know. You’ll use it here to approve what your agent wants to do.</p>
      <form
        onSubmit={send(async () => {
          enter((await ask("token", { op: "set_up", code: typed.trim(), password })).token);
          go("/");
        })}
      >
        <Field label="Code" hint="The installer printed it, or trine setup-code did.">
          <Input autoFocus={!code} required value={typed} onChange={(e) => setTyped(e.target.value)} />
        </Field>
        <input hidden readOnly autoComplete="username" value="owner" />
        <Field label="New password" hint="At least 10 characters. Don’t give it to an agent.">
          <Input autoFocus={!!code} required type="password" autoComplete="new-password" value={password} onChange={(e) => setPassword(e.target.value)} />
        </Field>
        <Problem>{error}</Problem>
        <Button type="submit" kind="primary" disabled={sending}>
          Set up
        </Button>
      </form>
      <p className="small">
        Already done? <a href="/">Sign in</a>
      </p>
    </>
  );
}
function useSend() {
  const [sending, setSending] = useState(false);
  const [error, setError] = useState("");
  const send = (run: () => Promise<void>) => async (e: React.FormEvent) => {
    e.preventDefault();
    setSending(true);
    setError("");
    try {
      await run();
    } catch (e) {
      setError((e as Error).message);
      setSending(false);
    }
  };
  return { send, sending, error };
}
