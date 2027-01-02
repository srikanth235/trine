import { useEffect, useState, type ReactNode } from "react";
import { SignedOut, ask, type Action, type Change } from "./api";
import { ChooseAddress, opensAtHome } from "./pages/Address";
import { go, link } from "./route";
import { useAsk, useTrine } from "./state";
import { Button, Command, CopyButton, Picture, Problem, Says, copyText } from "./ui";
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

const LASTS = 10 * 60000;
/** What the owner pastes in a chat. Its code works once and not for long, so it is only made when
    they copy it. */
export function Message({ text, make, used }: { text?: string; make?: () => Promise<string>; used?: boolean }) {
  const [made, setMade] = useState(() => (text ? { text, until: Date.now() + LASTS } : null));
  const [copied, setCopied] = useState(false);
  const [error, setError] = useState("");
  const [, draw] = useState(0);
  useEffect(() => {
    const timer = setInterval(() => draw((n) => n + 1), 5000);
    return () => clearInterval(timer);
  }, []);
  const left = made ? Math.ceil((made.until - Date.now()) / 60000) : 0;
  const copy = async (now: string | null) => {
    setError("");
    try {
      const words = now ?? make!();
      const done = await copyText(words);
      if (!now) setMade({ text: await words, until: Date.now() + LASTS });
      setCopied(done);
      if (!done) setError("This browser didn’t let Trine copy it. Select the message and copy it yourself.");
    } catch (e) {
      if (!(e instanceof SignedOut)) setError((e as Error).message);
    }
  };
  const [first, ...rest] = ((!used && made?.text) || "Connect to my home server with Trine, then tell me how it’s doing.").split("\n\n");
  const over = !!made && !used && left <= 0;
  const good = !!made && !used && !over;
  return (
    <div className="message">
      <div className="words" role="group" aria-label="The message">
        <p>{first}</p>
        {rest.map((part) => (
          <pre key={part}>{part}</pre>
        ))}
      </div>
      <Button kind="primary" className="wide" disabled={over && !make} onClick={() => copy(good ? made.text : null)}>
        {copied && good ? "Copied. Now paste it in a chat" : "Copy message"}
      </Button>
      <p className="between mute">
        <span>
          {good
            ? "Works once, for " + (left === 1 ? "one more minute." : left + " more minutes.")
            : over
              ? "This code’s ten minutes are over."
              : "It comes with a code that works once."}
        </span>
        {good && make && (
          <Button kind="link" onClick={() => copy(null)}>
            New code
          </Button>
        )}
      </p>
      <Problem>{error}</Problem>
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
        <h2>Paste this in a chat</h2>
        <p className="mute">In your Claude, ChatGPT or Grok app. This is the only time you see it.</p>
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
