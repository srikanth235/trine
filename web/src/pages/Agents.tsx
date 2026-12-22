import { useState } from "react";
import { ask, type Account, type Agent } from "../api";
import { glyphs } from "../art";
import { refresh, useAsk, useTrine } from "../state";
import { Button, Command, CopyButton, Field, Glyph, Input, Problem, Question, Tell, Says } from "../ui";
import { when } from "../words";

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
  const shut = (a: Account) =>
    show(
      <Question
        title={"Remove the agents of " + a.user + "?"}
        body={"Whatever runs as " + a.user + " can’t use Trine any more. What it did stays as it is, and stays on record."}
        word="Remove"
        danger
        run={async () => {
          await ask("remove_account", { user: a.user });
          refresh();
          say("The agents of " + a.user + " can’t use this server any more.");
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
      {made && <Token {...made} done={() => setMade(null)} />}
      {error && (
        <p>
          <Says>{error.message}</Says>
        </p>
      )}
      {data && data.accounts.length + data.agents.length > 0 && (
        <section className="narrow">
          <h2>Connected</h2>
          <div>
            {data.accounts.map((a) => (
              <Line key={"@" + a.user} name={"Agents of " + a.user} about="On this server." seen={a} remove={() => shut(a)} />
            ))}
            {data.agents.map((a) => (
              <Line key={a.name} name={a.name} about="With a token." seen={a} remove={() => remove(a)} />
            ))}
          </div>
        </section>
      )}
      {data && !made && (
        <>
          <Here first={!data.accounts.length} />
          <Elsewhere added={setMade} />
        </>
      )}
    </>
  );
}
function Line({ name, about, seen, remove }: { name: string; about: string; seen: { added: number; last_seen: number | null }; remove: () => void }) {
  return (
    <div className="line">
      <span className="agent-icon">
        <Glyph d={glyphs.agents} size={22} />
      </span>
      <span>
        <strong>{name}</strong>
        <small>
          {about} {seen.last_seen ? "Last seen " + when(seen.last_seen) : "Never seen. Added " + when(seen.added)}
        </small>
      </span>
      <Button kind="danger" className="outline" aria-label={"Remove " + name} onClick={remove}>
        Remove
      </Button>
    </div>
  );
}
function Here({ first }: { first: boolean }) {
  return (
    <section className="connect" aria-label="Connect the agents on this server">
      <h2>{first ? "Connect the agents on this server" : "Connect more agents on this server"}</h2>
      <p className="mute">
        Claude Code, Codex, OpenCode and Pi. Any other agent that speaks MCP can run <code>trine mcp</code>.
      </p>
      <ol>
        <li>
          <h3>Run this in a terminal on this server</h3>
          <p className="mute">
            As the user your agents run as, not as root. It finds your agents, asks for your Trine password once and adds Trine to each. There is no token to
            keep.
          </p>
          <Command>trine connect-agents</Command>
        </li>
        <li>
          <h3>Say hello</h3>
          <p className="mute">
            Start your agent again, and ask it something. This works from its phone app too. When it wants something that needs you, it asks you there. Erasing
            for good and typing secrets stay in this dashboard.
          </p>
          <Tell>How is my Trine server doing?</Tell>
        </li>
      </ol>
    </section>
  );
}
function Elsewhere({ added }: { added: (made: { name: string; token: string }) => void }) {
  const [name, setName] = useState("");
  const [error, setError] = useState("");
  return (
    <section className="narrow">
      <h2>Agents on another computer</h2>
      <p>
        First connect the agents on this server, as above. Then add this as an MCP server on the other computer, with your user and this server’s name. It needs
        an SSH key. For Claude Code:
      </p>
      <Command>claude mcp add --scope user trine -- ssh you@your-server trine mcp --as laptop</Command>
      <details>
        <summary>Use a token instead</summary>
        <p>
          For a Linux computer that has the <code>trine</code> command and can open this dashboard.
        </p>
        <form
          className="stack tight slender"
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
            <Button type="submit" kind="outline" disabled={!name}>
              Make a token
            </Button>
          </div>
        </form>
      </details>
    </section>
  );
}
function Token({ name, token, done }: { name: string; token: string; done: () => void }) {
  return (
    <section className="connect" aria-label={"Connect " + name}>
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
      <div>
        <Button kind="primary" onClick={done}>
          Done
        </Button>
      </div>
    </section>
  );
}
