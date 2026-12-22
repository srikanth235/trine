import { useState, type ReactNode } from "react";
import { ask, type Action } from "./api";
import { Button, Command, CopyButton, Says } from "./ui";
import { plainly } from "./words";

/** Something that stays hidden until the owner asks to see it. Trine keeps on record that they did. */
export function Secret({ name, what = name, about, by, children }: { name: string; what?: string; about?: string; by: Action | null; children?: ReactNode }) {
  const [value, setValue] = useState<string | null>(null);
  const [error, setError] = useState("");
  const tell = async (action: Action) => value ?? (await ask("change", { op: "propose", action, reason: "From the dashboard." })).told ?? "";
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

/** What the owner gets to see once, for having approved it. */
export function Told({ action, told, done }: { action: Action; told: string; done: () => void }) {
  return (
    <section className="connect" aria-label="Only shown now">
      {action.do === "add_agent" ? (
        <Token name={action.name} token={told} />
      ) : (
        <>
          <h2>{action.do === "show_secret" ? action.secret + " of " + action.app : "The backup password"}</h2>
          <p className="mute">Only you see this. Your agent doesn’t.</p>
          <Command>{told}</Command>
        </>
      )}
      <div>
        <Button kind="primary" onClick={done}>
          Done
        </Button>
      </div>
    </section>
  );
}
const Token = ({ name, token }: { name: string; token: string }) => (
  <>
    <h2>Connect {name}</h2>
    <p className="mute">Do this in a terminal on the other computer, as the user your agent runs as.</p>
    <ol>
      <li>
        <h3>Save its token</h3>
        <p className="mute">This is the only time it’s shown. Anyone who has it can do what the agent can.</p>
        <Command>{"mkdir -p ~/.config/trine\n(umask 077; echo '" + token + "' > ~/.config/trine/token)"}</Command>
      </li>
      <li>
        <h3>Add Trine to the agent</h3>
        <p className="mute">For Claude Code. Others that speak MCP take the same command, with the same address in TRINE_URL.</p>
        <Command>{"claude mcp add --scope user trine -- env TRINE_URL=" + location.origin + " trine mcp"}</Command>
      </li>
    </ol>
  </>
);
