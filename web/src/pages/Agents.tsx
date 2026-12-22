import { useState } from "react";
import { ask, type Agent } from "../api";
import { glyphs } from "../art";
import { refresh, useAsk, useTrine } from "../state";
import { Button, Command, Field, Glyph, Input, Problem, Question, Tell, Says } from "../ui";
import { when } from "../words";

const kinds = [
  { name: "Claude Code", id: "claude" },
  { name: "OpenCode", id: "opencode" },
  { name: "Pi", id: "pi" },
];
export function Agents() {
  const { data, error } = useAsk("agents", {});
  const { show, say } = useTrine();
  const [made, setMade] = useState<{ name: string; token: string } | null>(null);
  const remove = (a: Agent) =>
    show(
      <Question
        title={"Remove " + a.name + "?"}
        body="Its token stops working at once. What it did stays as it is, and stays on record."
        word="Remove"
        danger
        run={async () => {
          await ask("remove_agent", { name: a.name });
          if (made?.name === a.name) setMade(null);
          refresh();
          say(a.name + " can’t use this server any more.");
        }}
      />,
    );
  return (
    <>
      <section className="title">
        <div>
          <h1>Agents</h1>
          <p>They look after your apps, and ask you before anything that reaches further or can’t be undone.</p>
        </div>
      </section>
      {made && <Connect {...made} done={() => setMade(null)} />}
      {error && (
        <p>
          <Says>{error.message}</Says>
        </p>
      )}
      {data && data.agents.length > 0 && (
        <section className="narrow">
          <h2>Connected</h2>
          <div>
            {data.agents.map((a) => (
              <div key={a.name} className="line">
                <span className="agent-icon">
                  <Glyph d={glyphs.agents} size={22} />
                </span>
                <span>
                  <strong>{a.name}</strong>
                  <small>{a.last_seen ? "Last seen " + when(a.last_seen) : "Never seen. Added " + when(a.added)}</small>
                </span>
                <Button kind="danger" className="outline" aria-label={"Remove " + a.name} onClick={() => remove(a)}>
                  Remove
                </Button>
              </div>
            ))}
          </div>
        </section>
      )}
      {!made && data && <Add first={!data.agents.length} added={setMade} />}
    </>
  );
}
function Add({ first, added }: { first: boolean; added: (made: { name: string; token: string }) => void }) {
  const [name, setName] = useState("");
  const [error, setError] = useState("");
  return (
    <section className="slender">
      <h2>{first ? "Connect your first agent" : "Connect another"}</h2>
      <form
        className="stack tight"
        onSubmit={async (e) => {
          e.preventDefault();
          setError("");
          try {
            const { token } = await ask("add_agent", { name });
            added({ name, token });
            setName("");
            refresh();
          } catch (e) {
            setError((e as Error).message);
          }
        }}
      >
        <Field label="Name" hint="You’ll see it next to everything the agent does.">
          <Input
            required
            maxLength={32}
            placeholder="study-laptop"
            value={name}
            onChange={(e) =>
              setName(
                e.target.value
                  .toLowerCase()
                  .replace(/[^a-z0-9]+/g, "-")
                  .replace(/^[-0-9]+/, ""),
              )
            }
          />
        </Field>
        <Problem>{error}</Problem>
        <div>
          <Button type="submit" kind="primary" disabled={!name}>
            Connect
          </Button>
        </div>
      </form>
    </section>
  );
}
function Connect({ name, token, done }: { name: string; token: string; done: () => void }) {
  const [kind, setKind] = useState(kinds[0]);
  return (
    <section className="connect" aria-label={"Connect " + name}>
      <h2>Connect {name}</h2>
      <p className="mute">Do this in a terminal on this server, as the user your agent runs as.</p>
      <ol>
        <li>
          <h3>Save its token</h3>
          <p className="mute">This is the only time it’s shown. Anyone who has it can do what the agent can.</p>
          <Command>{"mkdir -p ~/.config/trine\n(umask 077; echo '" + token + "' > ~/.config/trine/token)"}</Command>
        </li>
        <li>
          <h3>Give it the skill</h3>
          <div className="chips" role="group" aria-label="Which agent it is">
            {kinds.map((k) => (
              <button key={k.name} type="button" aria-pressed={k === kind} onClick={() => setKind(k)}>
                {k.name}
              </button>
            ))}
          </div>
          <Command>{"trine skill install " + kind.id}</Command>
        </li>
        <li>
          <h3>Say hello</h3>
          <p className="mute">Start {kind.name} again, and ask it something.</p>
          <Tell>How is my Trine server doing?</Tell>
        </li>
      </ol>
      <details>
        <summary>The agent runs on another computer</summary>
        <p>
          With Claude Code there, and an SSH key for this server: do step 1 here, then run this on the other computer, with your user and the server’s name.
        </p>
        <Command>claude mcp add --scope user trine -- ssh you@your-server trine mcp</Command>
        <p>
          Or, if it runs Linux and has <code>trine</code> installed: do steps 1 and 2 there, and tell it where this server is, in the shell’s profile.
        </p>
        <Command>{"export TRINE_URL=" + location.origin}</Command>
      </details>
      <div>
        <Button kind="primary" onClick={done}>
          Done
        </Button>
      </div>
    </section>
  );
}
