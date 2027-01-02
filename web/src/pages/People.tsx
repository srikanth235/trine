import { useState } from "react";
import type { Action, Reply, Role } from "../api";
import { glyphs } from "../art";
import { Told, type ToldText } from "../secret";
import { useAsk, useTrine } from "../state";
import { Button, Field, Glyph, Input, Problem, Question, Says } from "../ui";
import { way } from "../way";
import { capital, list, nameFrom, titleOf } from "../words";
import { ChooseAddress, opensAtHome } from "./Address";

type Everyone = Extract<Reply, { reply: "people" }>;
type Person = Everyone["people"][number];
type Made = { action: Action; told: ToldText };
type Guest = Omit<Extract<Action, { do: "invite" }>, "do">;
const roles: Record<Role, { is: string; about: string }> = {
  admin: { is: "an admin", about: "Runs the apps." },
  member: { is: "a member", about: "Uses the apps." },
  viewer: { is: "a viewer", about: "Only looks." },
};

export function People() {
  const { data, error } = useAsk("people", {});
  const places = useAsk("agents", {}).data?.places ?? [];
  const { status, change } = useTrine();
  const [made, setMade] = useState<Made | null>(null);
  const home = opensAtHome(status.address);
  // On a connected device, a link that opens only on the server leads nowhere. Someone can still be added to connect theirs.
  const links = home || !way.onPhone;
  const make = async (action: Action) => {
    const { told } = await change(action);
    if (told) setMade({ action, told });
    scrollTo(0, 0);
  };
  const invite = (guest: Guest) => make({ do: "invite", ...guest });
  const connect = (person: string) => {
    const names = Array.from({ length: places.length + 1 }, (_, i) => person.slice(0, 22) + "-device" + (i ? "-" + (i + 1) : ""));
    const name = names.find((name) => !places.some((place) => place.name === name))!;
    return make({ do: "pair", name, phone: true, person });
  };
  return (
    <>
      <section className="title">
        <div>
          <h1>People</h1>
          <p>Everyone has one sign-in for all their apps. It’s a passkey on their own phone or computer, so there are no passwords to share.</p>
        </div>
      </section>
      {made && <Told {...made} done={() => setMade(null)} />}
      {error && (
        <p>
          <Says>{error.message}</Says>
        </p>
      )}
      {data && !data.there && (
        <section className="narrow">
          <h2>Nobody has a sign-in yet</h2>
          <p className="mute">The app Pocket ID keeps them. It comes along with the first app that needs it, or you can get it now.</p>
          <div>
            <a className="btn primary" href="/catalog/pocket-id">
              Get Pocket ID
            </a>
          </div>
        </section>
      )}
      {data?.there && data.people.length > 0 && (
        <section className="narrow">
          <h2>They can sign in</h2>
          <div>
            {data.people.map((person) => (
              <Line key={person.name} person={person} opens={data.opens} invite={links ? invite : undefined} connect={data.phones ? connect : undefined} />
            ))}
          </div>
        </section>
      )}
      {data?.there && !home && <AddressFirst phones={data.phones} />}
      {data?.there && !made && (links || data.phones) && <Invite first={!data.people.length} opens={data.opens} invite={invite} links={links} />}
    </>
  );
}
/** Without an address, a link is no use on anyone's own device. */
function AddressFirst({ phones }: { phones: boolean }) {
  return (
    <section className="needs-you narrow">
      <h2>Links don’t open on other devices yet</h2>
      <p>
        <Says>
          Without an address for your home, a link opens only on the server itself, and on a computer that runs `trine connect`. Get the address first: a passkey
          works only at the address it was made for.
        </Says>
        {phones && " Or connect their device. That needs no address."}
      </p>
      <div>
        <ChooseAddress>Open it to everyone at home</ChooseAddress>
      </div>
    </section>
  );
}
type Inviting = { opens: Everyone["opens"]; invite: (guest: Guest) => Promise<void> };
type Ways = { invite?: Inviting["invite"]; connect?: (person: string) => Promise<void> };
function Line({ person, opens, invite, connect }: Ways & { person: Person; opens: Everyone["opens"] }) {
  const { show, change, setNotice } = useTrine();
  const { name, title, role, ready } = person;
  const says = (e: Error) => setNotice({ text: e.message });
  return (
    <div className="line person">
      <span className="agent-icon">
        <Glyph d={glyphs.person} size={22} />
      </span>
      <span>
        <strong>{title}</strong>
        <small>
          {capital(role)}. {ready ? "Signs in with a passkey." : "Hasn’t made a passkey yet."}
        </small>
      </span>
      <span className="actions">
        {invite && (
          <Button
            aria-label={"New link for " + title}
            title="For a first passkey, or one for another device"
            onClick={() => void invite({ person: name, title }).catch(says)}
          >
            New link
          </Button>
        )}
        {connect && (
          <Button
            aria-label={"Connect a device for " + title}
            title="Then their apps open on it from anywhere, signed in"
            onClick={() => void connect(name).catch(says)}
          >
            Connect a device
          </Button>
        )}
        <Button aria-label={"Change what " + title + " can do"} onClick={() => show(<Change person={person} opens={opens} />)}>
          Change
        </Button>
        <Button
          kind="danger"
          aria-label={"Remove " + title}
          onClick={() =>
            show(
              <Question
                title={"Remove " + title + "?"}
                body="They can’t sign in to any app any more. An app they have open can stay open until they sign out there. What they have in the apps stays."
                word="Remove"
                danger
                run={() => change({ do: "remove_person", person: name })}
              />,
            )
          }
        >
          Remove
        </Button>
      </span>
    </div>
  );
}
function Change({ person, opens }: { person: Person; opens: Everyone["opens"] }) {
  const { change } = useTrine();
  const [role, setRole] = useState(person.role);
  return (
    <Question
      title={"What can " + person.title + " do?"}
      body="It counts in an app from the next time they sign in there."
      word="Change"
      ready={role !== person.role}
      run={() => change({ do: "set_role", person: person.name, role })}
    >
      <Roles role={role} pick={setRole} opens={opens} />
    </Question>
  );
}
function Roles({ role, pick, opens }: { role: Role; pick: (role: Role) => void; opens: Everyone["opens"] }) {
  const { status } = useTrine();
  const apps = (role: Role) =>
    Object.entries(opens)
      .filter(([, who]) => who.includes(role))
      .map(([app]) => titleOf(app, status));
  return (
    <fieldset>
      <legend className="sr">What they can do</legend>
      {(Object.keys(roles) as Role[]).map((is) => (
        <label key={is} className="tick">
          <input type="radio" name="role" checked={role === is} onChange={() => pick(is)} />
          <span>
            {capital(is)}
            <small>
              {roles[is].about} {apps(is).length ? "Opens " + list(apps(is)) + "." : "No app lets them in yet."}
            </small>
          </span>
        </label>
      ))}
    </fieldset>
  );
}
function Invite({ first, opens, invite, links }: Inviting & { first: boolean; links: boolean }) {
  const { status } = useTrine();
  const [title, setTitle] = useState("");
  const [role, setRole] = useState<Role>("member");
  const [error, setError] = useState("");
  const person = nameFrom(title);
  return (
    <section className="connect" aria-label={first ? "Make your own sign-in" : "Invite someone"}>
      <h2>{first ? "Make your own sign-in first" : "Invite someone"}</h2>
      <p className="mute">
        {!links
          ? first
            ? "Your apps then know you on this device. After that you can add others."
            : "You get no link here. Connect their device afterwards, at their name."
          : !opensAtHome(status.address)
            ? "You get a link that works once, to make a passkey with."
            : first
              ? "You get a link that works once. Open it on your phone or computer and make a passkey there. After that you can invite others."
              : "You get a link that works once. They open it on their own phone or computer and make a passkey there."}
      </p>
      <form
        className="stack tight slender"
        onSubmit={async (e) => {
          e.preventDefault();
          setError("");
          try {
            await invite({ person, title: title.trim(), role: first ? "admin" : role });
          } catch (e) {
            setError((e as Error).message);
          }
        }}
      >
        <Field label={first ? "Your name" : "Their name"} hint="The apps show it.">
          <Input required maxLength={40} autoCapitalize="words" placeholder="Sam" value={title} onChange={(e) => setTitle(e.target.value)} />
        </Field>
        {!first && <Roles role={role} pick={setRole} opens={opens} />}
        <Problem>{error}</Problem>
        <div>
          <Button type="submit" kind="primary" disabled={!person}>
            {links ? "Get the link" : "Add"}
          </Button>
        </div>
      </form>
    </section>
  );
}
/** Until someone has a sign-in, the apps that ask for one let nobody in. */
export function FirstSignIn() {
  const { status } = useTrine();
  const there = status.apps.some((app) => app.name === "pocket-id" && app.health === "healthy");
  const { data } = useAsk("people", there ? {} : null);
  if (!data?.there || data.people.length) return null;
  return (
    <section className="needs-you">
      <h2>Make your own sign-in</h2>
      <p>Your apps ask who you are, and nobody has a sign-in yet. It takes a minute, and then it’s one passkey for all of them.</p>
      <div>
        <a className="btn primary" href="/people">
          Make it
        </a>
      </div>
    </section>
  );
}
