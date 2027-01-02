import { useState, type ReactNode } from "react";
import { ask, type Action, type Change } from "./api";
import { Message } from "./chats";
import { ChooseAddress, opensAtHome } from "./pages/Address";
import { go, link } from "./route";
import { useAsk, useTrine } from "./state";
import { Button, Command, CopyButton, Picture, Says } from "./ui";
import { way } from "./way";
import { plainly } from "./words";

/** Something that stays hidden until the owner asks to see it. Trine keeps on record that they did. */
export function Secret({ name, what = name, about, by, children }: { name: string; what?: string; about?: string; by: Action | null; children?: ReactNode }) {
  const [value, setValue] = useState<string | null>(null);
  const [error, setError] = useState("");
  const tell = async (action: Action) => {
    if (value !== null) return value;
    const result = await ask("change", { op: "propose", action, reason: "From the dashboard." });
    if (result.state === "waiting") {
      go(link("changes", result.id));
      throw Error("Complete the private review to see the value.");
    }
    if (!result.told) throw Error("The value is unavailable. Check the change.");
    return result.told.text;
  };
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

export type ToldText = NonNullable<Change["told"]>;
/** What the owner gets to see once, for having approved it. */
export function Told({ action, told, done }: { action: Action; told: ToldText; done: () => void }) {
  const { status } = useTrine();
  if (action.do === "pair" && !action.name)
    return (
      <section className="connect" aria-label="Only shown now">
        <h2>Ask in a chat</h2>
        <p className="mute">Trine opens the app with a message in it. Send it, and that chat can look after your server. This is the only time you see it.</p>
        <Message text={told.text} />
        <div>
          <Button onClick={done}>Done</Button>
        </div>
      </section>
    );
  const phone = action.do === "pair" && action.phone;
  const whose = action.do === "pair" && action.person ? "their" : "your";
  const guest = action.do === "invite" ? action.title || action.person : null;
  if (guest && way.onPhone && !opensAtHome(status.address)) return <NoLink guest={guest} done={done} />;
  const title = guest
    ? "The link for " + guest
    : action.do === "pair"
      ? phone
        ? `Connect ${whose} phone, tablet or computer`
        : action.cloud
          ? "Connect your cloud sessions"
          : "Pair " + action.name
      : action.do === "show_secret"
        ? action.secret + " of " + action.app
        : "The backup password";
  return (
    <section className="connect" aria-label="Only shown now">
      <h2>{title}</h2>
      <p className="mute">
        {phone
          ? `This is the only time you see it. The device can be anywhere, also away from your network.`
          : guest
            ? "This is the only time you see it. Whoever opens it first gets this sign-in."
            : told.steps?.length
              ? "This is the only time you see it. Whoever has it can do what your agents can."
              : "Only you see this. Your agent doesn’t."}
      </p>
      {!!told.qr?.length && <Picture rows={told.qr} label={phone ? `Code that connects ${whose} device` : guest ? "Code with the link" : "QR code"} />}
      {told.steps?.length ? (
        told.steps.map((step, i) => (
          <div className="stack tight" key={step.copy}>
            <p>
              <Says>{step.about}</Says>
            </p>
            <Command read={phone && i === 0}>{step.copy}</Command>
          </div>
        ))
      ) : (
        <Command>{told.text}</Command>
      )}
      <div>
        <Button kind="primary" onClick={done}>
          Done
        </Button>
      </div>
    </section>
  );
}
/** On a connected device, without an address at home: the link opens only on the server, so showing it is no help. */
function NoLink({ guest, done }: { guest: string; done: () => void }) {
  const phones = useAsk("people", {}).data?.phones;
  return (
    <section className="connect" aria-label="What comes first">
      <h2>{guest} is in, but the link doesn’t open on other devices yet</h2>
      <p>
        It opens only on the server itself, so it isn’t shown here. Get an address for your home first, then make a new link under <a href="/people">People</a>.
        {phones && " Or connect their device there. That needs no address."}
      </p>
      <div className="actions">
        <ChooseAddress>Open it to everyone at home</ChooseAddress>
        <Button onClick={done}>Done</Button>
      </div>
    </section>
  );
}
