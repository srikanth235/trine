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
          <Phone />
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
          <p className="mute">Start your agent again, and ask it something. This works from its phone app too.</p>
          <Tell>How is my Trine server doing?</Tell>
        </li>
      </ol>
    </section>
  );
}
/** The address is as good as the owner's approval, so it only shows on request. */
function Phone() {
  const { data, error } = useAsk("messages", {});
  const { show, say } = useTrine();
  const [seen, setSeen] = useState<"" | "asked" | "new">("");
  const change = (title: string, body: string, word: string, to: "new" | "nowhere", said: string) =>
    show(
      <Question
        title={title}
        body={body}
        word={word}
        danger={to === "nowhere"}
        run={async () => {
          await ask("send_messages", { to });
          setSeen(to === "new" ? "new" : "");
          refresh();
          say(said);
        }}
      />,
    );
  const url = data?.url;
  const topic = url?.startsWith("https://ntfy.sh/") ? url.slice("https://ntfy.sh/".length) : null;
  return (
    <section className="narrow" aria-label="Messages on your phone">
      <h2>Messages on your phone</h2>
      <p className="mute">
        Trine tells you when something needs you. When an agent asks to do something, the message has a code. Give the agent that code in your chat, and it’s
        approved.
      </p>
      {error && (
        <p>
          <Says>{error.message}</Says>
        </p>
      )}
      {url && !seen && (
        <div className="actions">
          <Button kind="outline" onClick={() => setSeen("asked")}>
            Show the address
          </Button>
        </div>
      )}
      {url && seen && (
        <>
          <p>
            Install the free app <strong>ntfy</strong> on your phone and subscribe to {topic ? "this topic" : "this address"}.
            {seen === "new" && " A first message is on its way."}
          </p>
          <div className="command">
            <pre tabIndex={0}>{topic ?? url}</pre>
            <CopyButton text={topic ?? url} label="Copy the address" />
          </div>
          <p className="mute">Keep it to yourself, and never give it to an agent. Whoever knows it can read the codes.</p>
        </>
      )}
      {data && !url && <OwnAddress done={() => setSeen("new")} />}
      {url && (
        <div className="actions">
          <Button
            kind="outline"
            onClick={() =>
              change(
                "Make a new address?",
                "The old one gets no more messages, and its codes stop working.",
                "Make a new one",
                "new",
                "There is a new address.",
              )
            }
          >
            New address
          </Button>
          <Button
            kind="danger"
            className="outline"
            onClick={() => change("Turn messages off?", "You’ll decide in this dashboard only.", "Turn off", "nowhere", "Messages are off.")}
          >
            Turn off
          </Button>
        </div>
      )}
    </section>
  );
}
function OwnAddress({ done }: { done: () => void }) {
  const [url, setUrl] = useState("");
  const [error, setError] = useState("");
  const start = async (to: "new" | { url: string }) => {
    setError("");
    try {
      await ask("send_messages", { to });
      done();
      refresh();
    } catch (e) {
      setError((e as Error).message);
    }
  };
  return (
    <>
      <div className="actions">
        <Button kind="primary" onClick={() => start("new")}>
          Turn on
        </Button>
      </div>
      <p className="mute">The messages go through ntfy.sh, a free public service, at an address that nobody can guess.</p>
      <details>
        <summary>Use my own ntfy server</summary>
        <form
          className="stack tight slender"
          onSubmit={(e) => {
            e.preventDefault();
            start({ url });
          }}
        >
          <Field label="Address" hint="With a topic that nobody can guess.">
            <Input type="url" required placeholder="https://ntfy.example.org/topic" value={url} onChange={(e) => setUrl(e.target.value)} />
          </Field>
          <div>
            <Button type="submit" kind="outline" disabled={!url}>
              Use this address
            </Button>
          </div>
        </form>
      </details>
      <Problem>{error}</Problem>
    </>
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
