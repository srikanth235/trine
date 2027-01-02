import { useEffect, useRef, useState, type ReactNode } from "react";
import { Button, Mark, Problem } from "../ui";
import { Scene, type State } from "./Scene";

type Step = {
  title: string;
  /** How the home in the picture is. What is asleep there wakes up while `run` runs. */
  scene: State;
  art?: ReactNode;
  children?: ReactNode;
  /** What the owner types, and what is said below it. */
  fields?: ReactNode;
  act?: string;
  doing?: string;
  run?: () => Promise<void>;
  /** What went wrong, for the owner. */
  why?: (error: Error) => string;
  other?: [word: string, run: () => void];
};
/** One thing at a time: everything that comes before the dashboard. */
export const Step = (step: Step) => <Screen key={step.title} {...step} />;

let first = true;
function Screen({ title, scene, art, children, fields, act, doing = "One moment…", run, why, other }: Step) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const heading = useRef<HTMLHeadingElement>(null);
  useEffect(() => {
    document.title = title + " · Trine";
    // The button that led here is gone, so a screen reader starts at the new title.
    if (!first) heading.current?.focus({ preventScroll: true });
    first = false;
  }, []);
  return (
    <main className="step">
      <div className="view">
        <Mark />
        <Scene state={busy && scene === "asleep" ? "awake" : scene} />
      </div>
      <form
        onSubmit={(e) => {
          e.preventDefault();
          if (busy || !run) return;
          setBusy(true);
          setError("");
          // Straight from the tap: a phone shows its fingerprint sheet for nothing else.
          run()
            .catch((e) => setError((why ?? ((e: Error) => e.message))(e)))
            .finally(() => setBusy(false));
        }}
      >
        {art}
        <h1 ref={heading} tabIndex={-1}>
          {title}
        </h1>
        <div className="says">{children}</div>
        {fields}
        <Problem>{error}</Problem>
        <div className="acts">
          {act && (
            <Button type="submit" kind="primary" disabled={busy}>
              {busy ? doing : act}
            </Button>
          )}
          {other && (
            <Button kind="link" className={busy ? "away" : ""} onClick={other[1]}>
              {other[0]}
            </Button>
          )}
        </div>
      </form>
    </main>
  );
}
