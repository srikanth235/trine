import { useState, type ReactNode } from "react";
import { ask, type Action, type Change } from "./api";
import { Button, Command, CopyButton, Says } from "./ui";
import { plainly } from "./words";

/** Something that stays hidden until the owner asks to see it. Trine keeps on record that they did. */
export function Secret({ name, what = name, about, by, children }: { name: string; what?: string; about?: string; by: Action | null; children?: ReactNode }) {
  const [value, setValue] = useState<string | null>(null);
  const [error, setError] = useState("");
  const tell = async (action: Action) => value ?? (await ask("change", { op: "propose", action, reason: "From the dashboard." })).told?.text ?? "";
  return (
    <div className="line secret">
      <span>
        <strong>{name}</strong>
        {about && <small>“{plainly(about)}”</small>}
        {value !== null && <code className="shown">{value}</code>}
        {error && (
          <small className="warn">
            <Says>{error}</Says>
          </small>
        )}
      </span>
      {by ? (
        <>
          <Button
            aria-label={(value === null ? "Reveal " : "Hide ") + what}
            onClick={async () => {
              setError("");
              if (value !== null) return setValue(null);
              try {
                setValue(await tell(by));
              } catch (e) {
                setError((e as Error).message);
              }
            }}
          >
            {value === null ? "Reveal" : "Hide"}
          </Button>
          <CopyButton text={() => tell(by)} label={"Copy " + what} />
        </>
      ) : (
        <small>Not set</small>
      )}
      {children}
    </div>
  );
}

export type ToldText = NonNullable<Change["told"]>;
/** What the owner gets to see once, for having approved it. */
export function Told({ action, told, done }: { action: Action; told: ToldText; done: () => void }) {
  const title =
    action.do === "pair"
      ? action.cloud
        ? "Connect your cloud sessions"
        : "Pair " + action.name
      : action.do === "show_secret"
        ? action.secret + " of " + action.app
        : "The backup password";
  return (
    <section className="connect" aria-label="Only shown now">
      <h2>{title}</h2>
      <p className="mute">
        {told.steps?.length ? "This is the only time you see it. Whoever has it can do what your agents can." : "Only you see this. Your agent doesn’t."}
      </p>
      {told.steps?.length ? (
        told.steps.map((step) => (
          <div className="stack tight" key={step.copy}>
            <p>
              <Says>{step.about}</Says>
            </p>
            <Command>{step.copy}</Command>
          </div>
        ))
      ) : (
        <Command>{told.text}</Command>
      )}
      <div>
        <Button kind="primary" onClick={done}>
          Done
        </Button>
      </div>
    </section>
  );
}
