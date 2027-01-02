import { useState } from "react";
import type { Reply } from "../api";
import { OwnerFactor } from "../OwnerFactor";
import { Message, Told, type ToldText } from "../secret";
import { useAsk, useTrine } from "../state";
import { Button, Problem, Question, Says } from "../ui";
import { way } from "../way";
import { capital, when, yourPhone } from "../words";

type Place = Extract<Reply, { reply: "agents" }>["places"][number];
const apps: Record<string, string> = { claude: "Claude", chatgpt: "ChatGPT", grok: "Grok" };
/** `claude`, or `claude-chat` where a computer was called `claude` first. */
const nameOf = ({ name, kind, person }: Place) => {
  if (kind === "chat") return apps[name.replace(/-chat$/, "")] ?? "Another chat app";
  if (person) return capital(person) + "’s phone" + (/-phone(-\d+)$/.exec(name)?.[1].replace("-", " ") ?? "");
  return kind === "phone" ? yourPhone(name) : name;
};
/** Where the apps get the plugin. */
const home = "srikanth235/trine";
const skill = <a href={`https://github.com/${home}/releases/latest/download/trine-skill.zip`}>this file</a>;
const kinds: Record<Place["kind"], { about: string; gone: string }> = {
  chat: { about: "", gone: "It can’t reach your server any more. Your apps keep running. To connect it again, paste a new message." },
  phone: { about: "", gone: "It can’t open Trine any more, until you connect it again." },
  user: { about: "Agents on this server.", gone: "Whatever runs as this user can’t use Trine any more. Your apps keep running." },
  device: { about: "A computer.", gone: "It can’t reach Trine any more, nor open this dashboard. Your apps keep running." },
  cloud: { about: "Cloud sessions.", gone: "Their key stops working at once. Your apps keep running." },
};

export function Agents() {
  const { data, error } = useAsk("agents", {});
  return (
    <>
      <section className="title">
        <div>
          <h1>Agents</h1>
          <p>Look after your server from the Claude, ChatGPT or Grok app you already use.</p>
        </div>
      </section>
      <Chat known={data?.places} />
      <Connected places={data?.places} problem={error?.message} />
      {data && <BigChanges phone={data.places.some(({ kind, person }) => kind === "phone" && !person)} taken={data.places.map(({ name }) => name)} />}
    </>
  );
}

function Chat({ known }: { known?: Place[] }) {
  const { change } = useTrine();
  // Who was there when the code was made. Whoever is new since then came with it, also as one more chat.
  const [before, setBefore] = useState<Place[] | null>(null);
  const came = before && known?.find(({ name, kind, added }) => kind === "chat" && !before.some((place) => place.name === name && place.added === added));
  const make = async () => {
    const { told } = await change({ do: "pair" });
    if (!told) throw Error("Decide on it on the page that has opened. The message is there afterwards.");
    setBefore(known ?? []);
    return told.text;
  };
  return (
    <section className="agents" aria-labelledby="paste">
      <div>
        <h2 id="paste">Paste this in a chat</h2>
        <p className="mute">The same message works in all three apps.</p>
      </div>
      <Message make={make} used={!!came} />
      {came && (
        <p className="came" role="status">
          {nameOf(came)} is connected. Ask it anything about your server.
        </p>
      )}
      <details>
        <summary>First time? Set up your app once</summary>
        <p className="mute">On the app’s website: a setting so that a chat can reach your server, and the plugin that tells it what Trine can do.</p>
        <dl className="settings">
          <div>
            <dt>Claude</dt>
            <dd>Settings, Capabilities: turn on “Allow network egress” and choose “All domains”.</dd>
            <dd>
              Plugins, Add marketplace: type <code>{home}</code>, then add Trine.
            </dd>
          </div>
          <div>
            <dt>ChatGPT</dt>
            <dd>Settings, Data controls, Work network access: turn on “Allow public internet access”.</dd>
            <dd>Plugins, Skills, Create: upload {skill}.</dd>
          </div>
          <div>
            <dt>Grok</dt>
            <dd>Skills, Import: choose {skill}.</dd>
          </div>
        </dl>
      </details>
    </section>
  );
}

function Connected({ places, problem }: { places?: Place[]; problem?: string }) {
  const { show, change, status } = useTrine();
  const here = status.you.is === "owner" ? status.you.phone : null;
  const ask = (place: Place) =>
    show(
      <Question
        title={place.name === here ? "Disconnect this phone?" : "Disconnect " + nameOf(place) + "?"}
        body={kinds[place.kind].gone}
        word="Disconnect"
        danger
        run={() => change({ do: "shut_out", name: place.name })}
      />,
    );
  return (
    <section className="agents">
      <h2>Connected</h2>
      {problem && (
        <p>
          <Says>{problem}</Says>
        </p>
      )}
      {places?.length === 0 && <p className="mute">Nothing is connected.</p>}
      {!!places?.length && (
        <div>
          {places.map((place) => (
            <div className="line" key={place.name}>
              <span>
                <strong>{place.kind === "phone" ? capital(nameOf(place)) : nameOf(place)}</strong>
                <small>
                  {place.name === here ? "The phone you’re on." : place.person ? "For their apps." : kinds[place.kind].about} {place.last_seen ? "Used " + when(place.last_seen) : "Not used yet"}
                </small>
              </span>
              <Button kind="outline" aria-label={"Disconnect " + nameOf(place)} onClick={() => ask(place)}>
                Disconnect
              </Button>
            </div>
          ))}
        </div>
      )}
    </section>
  );
}

/** What a chat can't answer for the owner. */
function BigChanges({ phone, taken }: { phone: boolean; taken: string[] }) {
  const { change } = useTrine();
  const [told, setTold] = useState<ToldText | null>(null);
  const [error, setError] = useState("");
  // The first name that is free, as nobody has more than a few phones.
  const name = ["phone", ...Array.from({ length: 98 }, (_, i) => "phone-" + (i + 2))].find((name) => !taken.includes(name))!;
  if (told)
    return (
      <div className="agents">
        <Told action={{ do: "pair", name, phone: true }} told={told} done={() => setTold(null)} />
      </div>
    );
  return (
    <section className="agents">
      <h2>Changes only you can make</h2>
      <p className="mute">
        Some wait for you, such as erasing an app for good. Your chat gives you a link to them.{" "}
        {phone || way.onPhone ? "Your phone opens it from anywhere." : "Connect your phone to open it from anywhere."}
      </p>
      <Problem>{error}</Problem>
      {!way.onPhone && (
        <div>
          <Button
            onClick={async () => {
              setError("");
              try {
                setTold((await change({ do: "pair", name, phone: true })).told ?? null);
              } catch (e) {
                setError((e as Error).message);
              }
            }}
          >
            {phone ? "Connect another phone" : "Connect your phone"}
          </Button>
        </div>
      )}
      <details>
        <summary>Also ask for an authenticator code</summary>
        <OwnerFactor />
      </details>
    </section>
  );
}
