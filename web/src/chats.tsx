import { useEffect, useState } from "react";
import { SignedOut, type Reply } from "./api";
import { useAsk, useTrine } from "./state";
import { Button, Problem, copyText } from "./ui";

/** The apps whose chats can look after the server. Each opens with a message in it when that follows its
    address. None of them promises that, so the message is copied as well. */
export const chats = {
  claude: { name: "Claude", opens: "https://claude.ai/new?q=" },
  chatgpt: { name: "ChatGPT", opens: "https://chatgpt.com/?q=" },
  grok: { name: "Grok", opens: "https://grok.com/?q=" },
};
export type Place = Extract<Reply, { reply: "agents" }>["places"][number];
/** `claude`, or `claude-chat` where a computer was called `claude` first. */
export const chatOf = (place: string) => chats[place.replace(/-chat$/, "") as keyof typeof chats]?.name ?? "Another chat app";

/** Whoever asks something in an app gets there with one tap, and a new chat knows nothing of the server. So
    each gets a message that connects it. */
export function AskInChat() {
  const { change } = useTrine();
  const known = useAsk("agents", {}).data?.places;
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
    <section className="agents" aria-labelledby="ask">
      <div>
        <h2 id="ask">Ask in a chat</h2>
        <p className="mute">Trine opens the app with a message in it. Send it, and that chat can look after your server.</p>
      </div>
      <Message make={make} used={!!came} />
      {came && (
        <p className="came" role="status">
          {chatOf(came.name)} is connected. Ask it anything about your server.
        </p>
      )}
    </section>
  );
}

const LASTS = 10 * 60000;
/** What connects a chat. Its code works once and not for long, so it is only made when they want it. */
export function Message({ text, make, used }: { text?: string; make?: () => Promise<string>; used?: boolean }) {
  const [made, setMade] = useState(() => (text ? { text, until: Date.now() + LASTS } : null));
  const [opened, setOpened] = useState("");
  const [copied, setCopied] = useState(false);
  const [error, setError] = useState("");
  const [, draw] = useState(0);
  useEffect(() => {
    const timer = setInterval(() => draw((n) => n + 1), 5000);
    return () => clearInterval(timer);
  }, []);
  const left = made ? Math.ceil((made.until - Date.now()) / 60000) : 0;
  const over = !!made && !used && left <= 0;
  const ready = made && !used && !over ? made.text : null;
  /** Called in the click itself: no browser allows the copying later. */
  const copy = async (now: string | null) => {
    setError("");
    setOpened("");
    try {
      const words = now ?? make!();
      const done = await copyText(words);
      const text = await words;
      if (!now) setMade({ text, until: Date.now() + LASTS });
      setCopied(done);
      return text;
    } catch (e) {
      if (!(e instanceof SignedOut)) setError((e as Error).message);
      return null;
    }
  };
  const open = async (app: keyof typeof chats) => {
    const text = await copy(null);
    if (!text) return;
    setOpened(chats[app].name);
    // Some browsers allow no new page after the wait. By now the same button is a link, which always works.
    const page = window.open(chats[app].opens + encodeURIComponent(text), "_blank");
    if (page) page.opener = null;
  };
  const lasts = "It works once, for " + (left === 1 ? "one more minute." : left + " more minutes.");
  return (
    <div className="message">
      <div className="chats">
        {Object.entries(chats).map(([app, { name, opens }]) =>
          ready ? (
            <a key={app} className="btn wide" href={opens + encodeURIComponent(ready)} target="_blank" rel="noreferrer" onClick={() => setOpened(name)}>
              {name}
            </a>
          ) : (
            <Button key={app} kind="primary" className="wide" disabled={!make} onClick={() => open(app as keyof typeof chats)}>
              {name}
            </Button>
          ),
        )}
      </div>
      <p className="mute" role="status">
        {ready
          ? (opened ? `Send the message in ${opened}. Nothing there? Tap ${opened} again${copied ? ", or paste it: it’s copied" : ""}. ` : copied ? "Copied. Paste it in a chat. " : "") + lasts
          : over
            ? "That code’s ten minutes are over." + (make ? " Choose an app again for a new one." : "")
            : "Each message has a code of its own, which works once."}
      </p>
      {(make || ready) && (
        <Button
          kind="link"
          onClick={async () => {
            if ((await copy(ready)) === null) return;
            setCopied((done) => {
              if (!done) setError("This browser didn’t let Trine copy it. Select the message and copy it yourself.");
              return done;
            });
          }}
        >
          Copy the message instead
        </Button>
      )}
      {ready && (
        <details>
          <summary>What it says</summary>
          <div className="words" role="group" aria-label="The message">
            {ready.split("\n\n").map((part, i) => (i ? <pre key={part}>{part}</pre> : <p key={part}>{part}</p>))}
          </div>
        </details>
      )}
      <Problem>{error}</Problem>
    </div>
  );
}
