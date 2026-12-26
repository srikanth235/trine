import { useState } from "react";
import type { Action, Reply } from "../api";
import { OwnerFactor } from "../OwnerFactor";
import { glyphs } from "../art";
import { Told, type ToldText } from "../secret";
import { useAsk, useTrine } from "../state";
import { Button, Command, Field, Glyph, Input, Problem, Question, Tell, Says } from "../ui";
import { when } from "../words";

type Place = Extract<Reply, { reply: "agents" }>["places"][number];
type Made = { action: Action; told: ToldText };
const kinds: Record<Place["kind"], { about: string; gone: string }> = {
  user: { about: "A user of this server.", gone: "Whatever runs as this user can’t use Trine any more." },
  device: { about: "A paired computer.", gone: "It can’t reach Trine any more, nor open this dashboard." },
  cloud: { about: "Cloud sessions.", gone: "Their key stops working at once." },
};

export function Agents() {
  const { data, error } = useAsk("agents", {});
  const { show, change } = useTrine();
  const [made, setMade] = useState<Made | null>(null);
  const shutOut = ({ name, kind }: Place) =>
    show(
      <Question
        title={"Shut out " + name + "?"}
        body={kinds[kind].gone + " What was done from there stays as it is, and stays on record."}
        word="Shut out"
        danger
        run={() => change({ do: "shut_out", name })}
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
      <OwnerFactor />
      {made && <Told {...made} done={() => setMade(null)} />}
      {error && (
        <p>
          <Says>{error.message}</Says>
        </p>
      )}
      {data && data.places.length > 0 && (
        <section className="narrow">
          <h2>Connected</h2>
          <div>
            {data.places.map((place) => (
              <Line key={place.name} place={place} shutOut={() => shutOut(place)} />
            ))}
          </div>
        </section>
      )}
      {data && !made && (
        <>
          <Here first={!data.places.some((place) => place.kind === "user")} />
          <Elsewhere added={setMade} />
        </>
      )}
    </>
  );
}
function Line({ place, shutOut }: { place: Place; shutOut: () => void }) {
  return (
    <div className="line">
      <span className="agent-icon">
        <Glyph d={glyphs.agents} size={22} />
      </span>
      <span>
        <strong>{place.name}</strong>
        <small>
          {kinds[place.kind].about} {place.last_seen ? "Last seen " + when(place.last_seen) : "Never seen. Added " + when(place.added)}
        </small>
      </span>
      <Button kind="danger" className="outline" aria-label={"Shut out " + place.name} onClick={shutOut}>
        Shut out
      </Button>
    </div>
  );
}
function Here({ first }: { first: boolean }) {
  return (
    <section className="connect" aria-label="Connect the agents on this server">
      <h2>{first ? "Connect the agents on this server" : "Connect more agents on this server"}</h2>
      <p className="mute">
        Claude Code, Codex, Grok Build, OpenCode and Pi. Any other agent that speaks MCP can run <code>trine mcp</code>.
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
            Start your agent again and ask it something. When a change needs you, Grok Build gives you a link to decide here. Other agents can ask in
            chat. Always enter passwords in this dashboard.
          </p>
          <Tell>How is my Trine server doing?</Tell>
        </li>
      </ol>
    </section>
  );
}
function Elsewhere({ added }: { added: (made: Made) => void }) {
  const { change } = useTrine();
  const [cloud, setCloud] = useState(false);
  const [name, setName] = useState("");
  const [error, setError] = useState("");
  return (
    <section className="connect" aria-label="Connect agents somewhere else">
      <h2>Connect agents somewhere else</h2>
      <p className="mute">They find this server from anywhere, and nothing on your network is opened for it.</p>
      <form
        className="stack tight slender"
        onSubmit={async (e) => {
          e.preventDefault();
          setError("");
          const action: Action = { do: "pair", name, cloud };
          try {
            const { told } = await change(action);
            if (told) added({ action, told });
          } catch (e) {
            setError((e as Error).message);
          }
        }}
      >
        <fieldset>
          <legend>Where do they run?</legend>
          <label className="tick">
            <input type="radio" name="where" checked={!cloud} onChange={() => setCloud(false)} />
            <span>
              Another computer
              <small>It can open this dashboard and your apps too.</small>
            </span>
          </label>
          <label className="tick">
            <input type="radio" name="where" checked={cloud} onChange={() => setCloud(true)} />
            <span>
              Cloud sessions
              <small>Such as Claude Code on your phone. They can’t erase anything for good or see a password.</small>
            </span>
          </label>
        </fieldset>
        <Field label="Name" hint="You’ll see it next to everything done from there.">
          <Input
            required
            maxLength={32}
            placeholder={cloud ? "phone" : "laptop"}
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
            {cloud ? "Get a key" : "Get a code"}
          </Button>
        </div>
      </form>
    </section>
  );
}
