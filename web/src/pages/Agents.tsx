import { useState } from "react";
import { glyphs } from "../art";
import { Told } from "../secret";
import { useAsk, useTrine } from "../state";
import { Button, Command, Field, Glyph, Input, Problem, Question, Tell, Says } from "../ui";
import { when } from "../words";

export function Agents() {
  const { data, error } = useAsk("agents", {});
  const { show, change } = useTrine();
  const [made, setMade] = useState<{ name: string; token: string } | null>(null);
  const remove = (name: string, who: string, body: string) => () =>
    show(
      <Question
        title={"Remove " + who + "?"}
        body={body + " What it did stays as it is, and stays on record."}
        word="Remove"
        danger
        run={() => change({ do: "remove_agent", name })}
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
      {made && <Told action={{ do: "add_agent", name: made.name }} told={made.token} done={() => setMade(null)} />}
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
              <Line
                key={"@" + a.user}
                name={"Agents of " + a.user}
                about="On this server."
                seen={a}
                remove={remove("@" + a.user, "the agents of " + a.user, "Whatever runs as " + a.user + " can’t use Trine any more.")}
              />
            ))}
            {data.agents.map((a) => (
              <Line key={a.name} name={a.name} about="With a token." seen={a} remove={remove(a.name, a.name, "Its token stops working at once.")} />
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
            Start your agent again, and ask it something. This works from its phone app too. When something needs your OK, it asks you there. Only passwords
            that you type stay in this dashboard.
          </p>
          <Tell>How is my Trine server doing?</Tell>
        </li>
      </ol>
    </section>
  );
}
function Elsewhere({ added }: { added: (made: { name: string; token: string }) => void }) {
  const { change } = useTrine();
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
              const { told } = await change({ do: "add_agent", name });
              if (told) added({ name, token: told });
              setName("");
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
