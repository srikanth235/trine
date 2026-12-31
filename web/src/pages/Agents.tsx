import { useState } from "react";
import type { Action, Reply } from "../api";
import { OwnerFactor } from "../OwnerFactor";
import { glyphs } from "../art";
import { Told, type ToldText } from "../secret";
import { useAsk, useTrine } from "../state";
import { Button, Command, Field, Glyph, Input, Problem, Question, Tell, Says } from "../ui";
import { capital, when } from "../words";

type Place = Extract<Reply, { reply: "agents" }>["places"][number];
type Made = { action: Action; told: ToldText };
const kinds: Record<Place["kind"], { about: string; gone: string }> = {
  user: { about: "A user of this server.", gone: "Whatever runs as this user can’t use Trine any more." },
  device: { about: "A paired computer.", gone: "It can’t reach Trine any more, nor open this dashboard." },
  cloud: { about: "Cloud sessions.", gone: "Their key stops working at once." },
  phone: { about: "Your phone.", gone: "It can’t open Trine any more, until you connect it again." },
};

export function Agents() {
  const { data, error } = useAsk("agents", {});
  const { show, change, status } = useTrine();
  const here = status.you.is === "owner" ? status.you.phone : null;
  const [made, setMade] = useState<Made | null>(null);
  const shutOut = ({ name, kind }: Place) =>
    show(
      <Question
        title={name === here ? "Disconnect this phone?" : "Shut out " + name + "?"}
        body={kinds[kind].gone + " What was done from there stays as it is, and stays on record."}
        word={name === here ? "Disconnect" : "Shut out"}
        danger
        run={() => change({ do: "shut_out", name })}
      />,
    );
  return (
    <>
      <section className="title">
        <div>
          <h1>Agents</h1>
          <p>They look after your apps, and ask you before anything that reaches further or can’t be undone. You can answer from your phone.</p>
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
              <Line key={place.name} place={place} here={place.name === here} shutOut={() => shutOut(place)} />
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
function Line({ place, here, shutOut }: { place: Place; here: boolean; shutOut: () => void }) {
  return (
    <div className="line">
      <span className="agent-icon">
        <Glyph d={place.kind === "phone" ? glyphs.phone : glyphs.agents} size={22} />
      </span>
      <span>
        <strong>{place.name}</strong>
        <small>
          {here ? "The phone you’re on." : place.person ? capital(place.person) + "’s phone, for their apps." : kinds[place.kind].about} {place.last_seen ? "Last seen " + when(place.last_seen) : "Never seen. Added " + when(place.added)}
        </small>
      </span>
      <Button kind="danger" className="outline" aria-label={(here ? "Disconnect " : "Shut out ") + place.name} onClick={shutOut}>
        {here ? "Disconnect" : "Shut out"}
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
            Start your agent again. Supported clients can ask about routine changes. Use Trine’s private review for passwords, verification codes and sensitive changes.
          </p>
          <Tell>How is my Trine server doing?</Tell>
        </li>
      </ol>
    </section>
  );
}
const places = {
  phone: { name: "Your phone", about: "See how things are and approve changes from anywhere, in its browser.", such: "phone", get: "Show the code" },
  computer: { name: "Another computer", about: "Its agents can use this server, and you can open this dashboard and your apps there.", such: "laptop", get: "Get a code" },
  cloud: { name: "Cloud sessions", about: "Such as Claude Code on the web. They can’t erase anything for good or see a password.", such: "cloud", get: "Get a key" },
};
type Where = keyof typeof places;
function Elsewhere({ added }: { added: (made: Made) => void }) {
  const { change } = useTrine();
  const [where, setWhere] = useState<Where>("phone");
  const [name, setName] = useState("");
  const [error, setError] = useState("");
  return (
    <section className="connect" aria-label="Connect a phone, a computer or cloud sessions">
      <h2>Connect a phone, a computer or cloud sessions</h2>
      <p className="mute">They find this server from anywhere, and nothing on your network is opened for it.</p>
      <form
        className="stack tight slender"
        onSubmit={async (e) => {
          e.preventDefault();
          setError("");
          const action: Action = { do: "pair", name, cloud: where === "cloud", phone: where === "phone" };
          try {
            const { told } = await change(action);
            if (told) added({ action, told });
          } catch (e) {
            setError((e as Error).message);
          }
        }}
      >
        <fieldset>
          <legend>What do you want to connect?</legend>
          {(Object.keys(places) as Where[]).map((place) => (
            <label key={place} className="tick">
              <input type="radio" name="where" checked={where === place} onChange={() => setWhere(place)} />
              <span>
                {places[place].name}
                <small>{places[place].about}</small>
              </span>
            </label>
          ))}
        </fieldset>
        <Field label="Name" hint="You’ll see it next to everything done from there.">
          <Input
            required
            maxLength={32}
            placeholder={places[where].such}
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
            {places[where].get}
          </Button>
        </div>
      </form>
    </section>
  );
}
