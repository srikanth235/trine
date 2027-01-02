import { useState } from "react";
import { AskInChat, chatOf, type Place } from "../chats";
import { OwnerFactor } from "../OwnerFactor";
import { Told, type ToldText } from "../secret";
import { useAsk, useTrine } from "../state";
import { Button, Problem, Question, Says } from "../ui";
import { way } from "../way";
import { capital, when, yourPhone } from "../words";

const nameOf = ({ name, kind, person }: Place) => {
  if (kind === "chat") return chatOf(name);
  if (person) return capital(person) + "’s device" + (/-\d+$/.exec(name)?.[0].replace("-", " ") ?? "");
  return kind === "phone" ? yourPhone(name) : name;
};
/** Where the apps get the plugin. */
const home = "srikanth235/trine";
const skill = <a href={`https://github.com/${home}/releases/latest/download/trine-skill.zip`}>this file</a>;
const kinds: Record<Place["kind"], { about: string; gone: string }> = {
  chat: { about: "", gone: "It can’t reach your server any more. Your apps keep running. To connect it again, send it a new message." },
  phone: { about: "For you, in its browser.", gone: "It can’t open Trine any more, until you connect it again." },
  user: { about: "Agents on this server.", gone: "Whatever runs as this user can’t use Trine any more. Your apps keep running." },
  device: { about: "A paired computer, for its agents.", gone: "It can’t reach Trine any more, nor open this dashboard. Your apps keep running." },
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
      <AskInChat />
      <Apps />
      <Connected places={data?.places} problem={error?.message} />
      {data && <BigChanges phone={data.places.some(({ kind, person }) => kind === "phone" && !person)} taken={data.places.map(({ name }) => name)} />}
    </>
  );
}

/** What is only needed when a chat says that it is offline, or doesn't know what Trine is. */
function Apps() {
  return (
    <section className="agents">
      <details>
        <summary>A chat can’t reach your server?</summary>
        <p className="mute">On the app’s website, once:</p>
        <dl className="settings">
          <div>
            <dt>Claude</dt>
            <dd>Settings, Capabilities: turn on “Allow network egress” and choose “All domains”.</dd>
          </div>
          <div>
            <dt>ChatGPT</dt>
            <dd>Settings, Data controls, Work network access: turn on “Allow public internet access”.</dd>
          </div>
        </dl>
      </details>
      <details>
        <summary>Teach every new chat what Trine is</summary>
        <p className="mute">With the plugin you can say “my server” in any chat, and it knows what to do. On the app’s website, once:</p>
        <dl className="settings">
          <div>
            <dt>Claude</dt>
            <dd>
              Plugins, Add marketplace: type <code>{home}</code>, then add Trine.
            </dd>
          </div>
          <div>
            <dt>ChatGPT</dt>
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
        title={place.name === here ? "Disconnect this device?" : "Disconnect " + nameOf(place) + "?"}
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
                  {place.name === here ? "The device you’re on." : place.person ? "For their apps." : kinds[place.kind].about} {place.last_seen ? "Used " + when(place.last_seen) : "Not used yet"}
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
  // The first name that is free, as nobody has more than a few. What kind of device it is shows only later.
  const name = ["device", ...Array.from({ length: 98 }, (_, i) => "device-" + (i + 2))].find((name) => !taken.includes(name))!;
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
        {phone || way.onPhone ? "Your connected devices open it from anywhere." : "Connect your phone, tablet or computer to open it from anywhere."}
      </p>
      <Problem>{error}</Problem>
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
          {phone ? "Connect another device" : "Connect a device"}
        </Button>
      </div>
      <details>
        <summary>Also ask for an authenticator code</summary>
        <OwnerFactor />
      </details>
    </section>
  );
}
