import { useState } from "react";
import { AuthError, api, type VM } from "../api";
import { when } from "../model";
import { useConsole } from "../state";
import { Button, Chips, Field, Input, Problem } from "../ui";

type Letter = { id: string; subject: string; to: string; from: string; body: string; at: string; truncated: boolean };
type Folder = { address: string; messages: Letter[] };
const addresses = ["owner@trine.home.arpa", "notes@trine.home.arpa"];
const options = addresses.map((a) => <option key={a}>{a}</option>);
const boxes = ["Inbox", "Sent", "Compose"] as const;

/** The password lives only in this component and is gone once you leave the tab. */
export function Mailbox({ vm }: { vm: VM }) {
  const { say } = useConsole();
  const [account, setAccount] = useState(addresses[0]);
  const [password, setPassword] = useState("");
  const [folder, setFolder] = useState<Folder | null>(null);
  const [box, setBox] = useState<(typeof boxes)[number]>("Inbox");
  const [selected, setSelected] = useState("");
  const [waiting, setWaiting] = useState(false);
  const [error, setError] = useState("");
  const [to, setTo] = useState(addresses[1]);
  const [subject, setSubject] = useState("");
  const [body, setBody] = useState("");
  const load = async (next: "Inbox" | "Sent", send = false) => {
    setError("");
    setWaiting(true);
    const auth = btoa(account + ":" + password);
    try {
      if (send) {
        await api("mail", { auth, action: "send", to, subject, body });
        setSubject("");
        setBody("");
        say("Message handed to Stalwart.");
      }
      const result = await api<Folder>("mail", { auth, action: next.toLowerCase() });
      setFolder(result);
      setBox(next);
      setSelected(result.messages[0]?.id ?? "");
    } catch (e) {
      if (!(e instanceof AuthError)) setError((e as Error).message);
    } finally {
      setWaiting(false);
    }
  };
  if (!vm.healthy) return <p>Local mail isn’t running. Start it to read mail.</p>;
  if (!folder)
    return (
      <form
        className="stack tight slender"
        onSubmit={(e) => {
          e.preventDefault();
          void load("Inbox");
        }}
      >
        <h3>Open a mailbox</h3>
        <p className="mute">Accounts.command on your Mac copies the password. Messages stay on the Pi.</p>
        <Field label="Mailbox">
          <select
            value={account}
            onChange={(e) => {
              setAccount(e.target.value);
              setTo(addresses.find((a) => a !== e.target.value)!);
              setPassword("");
            }}
          >
            {options}
          </select>
        </Field>
        <Field label="Mailbox password">
          <Input required type="password" value={password} onChange={(e) => setPassword(e.target.value)} />
        </Field>
        <Problem>{error}</Problem>
        <div>
          <Button type="submit" kind="primary" disabled={waiting}>
            {waiting ? "Opening…" : "Open inbox"}
          </Button>
        </div>
      </form>
    );
  const item = folder.messages.find((m) => m.id === selected);
  return (
    <section>
      <div className="mail-bar">
        <strong>{folder.address}</strong>
        <Chips
          label="Mailbox folder"
          options={boxes}
          value={box}
          pick={(b) => {
            if (waiting) return;
            setError("");
            if (b === "Compose") setBox(b);
            else void load(b);
          }}
        />
        <Button disabled={waiting || box === "Compose"} onClick={() => void load(box as "Inbox" | "Sent")}>
          Refresh
        </Button>
        <Button
          disabled={waiting}
          onClick={() => {
            setFolder(null);
            setPassword("");
            setSubject("");
            setBody("");
            setError("");
          }}
        >
          Close mailbox
        </Button>
      </div>
      <Problem>{error}</Problem>
      {box === "Compose" ? (
        <form
          className="stack tight medium"
          onSubmit={(e) => {
            e.preventDefault();
            void load("Sent", true);
          }}
        >
          <Field label="To">
            <select value={to} onChange={(e) => setTo(e.target.value)}>
              {options}
            </select>
          </Field>
          <Field label="Subject">
            <Input required spellCheck maxLength={120} value={subject} onChange={(e) => setSubject(e.target.value)} />
          </Field>
          <Field label="Message">
            <textarea className="prose" required rows={8} maxLength={4000} value={body} onChange={(e) => setBody(e.target.value)} />
          </Field>
          <div>
            <Button type="submit" kind="primary" disabled={waiting}>
              {waiting ? "Sending…" : "Send locally"}
            </Button>
          </div>
        </form>
      ) : (
        <>
          <div className="letters">
            <div className="file-list">
              {folder.messages.map((m) => (
                <button key={m.id} type="button" aria-pressed={m.id === selected} onClick={() => setSelected(m.id)}>
                  <strong>{m.subject || "No subject"}</strong>
                  <small>{box === "Sent" ? "To " + m.to : m.from}</small>
                </button>
              ))}
              {!folder.messages.length && <p>No messages here yet.</p>}
            </div>
            {item && (
              <article>
                <h2 className="display">{item.subject || "No subject"}</h2>
                <p className="mute">
                  {item.from} to {item.to}, {when(Date.parse(item.at))}
                </p>
                <p className="letter">{item.body}</p>
                {item.truncated && <p className="mute">This message is shortened. Open it over IMAP to read the rest.</p>}
              </article>
            )}
          </div>
          <p className="mute">Latest 30 messages, plain text. Attachments are available over IMAP.</p>
        </>
      )}
    </section>
  );
}
