import { useEffect, useRef, useState, type ReactNode } from "react";
import { Button, Logo, Mark, Problem } from "../ui";
import { Scene, type State } from "./Scene";

type Step = {
  title: string;
  /** With the picture of the home the step fills the window. What is asleep there wakes up while `run` runs. */
  scene?: State;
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
/** One thing at a time, for a phone: everything that comes before the dashboard. */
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
    <main className={scene ? "step scenic" : "step"}>
      {scene ? (
        <div className="view">
          <Mark />
          <Scene state={busy && scene === "asleep" ? "awake" : scene} />
        </div>
      ) : (
        <Mark />
      )}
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
        {art && <div className="art">{art}</div>}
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

const Drawing = ({ size, width = 1.5, children }: { size: number; width?: number; children: ReactNode }) => (
  <svg aria-hidden width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth={width} strokeLinecap="round" strokeLinejoin="round">
    {children}
  </svg>
);
export const finger = (
  <span className="round">
    <Drawing size={84}>
      <path d="M12 4a8 8 0 0 0-8 8v3M12 4a8 8 0 0 1 8 8v2c0 2-.3 4-.8 5.5M8 20c-.6-1.5-.9-3-.9-5v-3a4.9 4.9 0 0 1 9.8 0v2c0 2.7-.5 5-1.4 7M12 11.5v3c0 2.5.3 4.5 1 6.5" />
    </Drawing>
  </span>
);
export const joined = (
  <span className="joined">
    <Drawing size={84}>
      <rect x="6.5" y="2.5" width="11" height="19" rx="2.5" />
      <path d="M11 18.5h2" />
    </Drawing>
    <i /> <i /> <i />
    <Drawing size={84}>
      <path d="M3 11l9-7 9 7v9H3z" />
      <circle cx="12" cy="14.5" r="2.5" />
    </Drawing>
  </span>
);
export const homeScreen = (
  <span className="icons" aria-hidden>
    {[...Array(9).keys()].map((i) => (
      <i key={i}>{i === 4 && <Logo size={32} />}</i>
    ))}
  </span>
);
