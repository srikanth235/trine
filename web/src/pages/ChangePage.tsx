import { useEffect, useState, type ReactNode } from "react";
import { ask, type Change, type Signed } from "../api";
import { glyphs } from "../art";
import { link } from "../route";
import { Told, type ToldText } from "../secret";
import { refresh, useAsk, useTrine } from "../state";
import { AppIcon, Back, Button, By, Field, FileText, Glyph, Input, Logo, Password, Problem, Question, Quote, appLink, Says } from "../ui";
import { way } from "../way";
import { capital, folderName, stateWord, titleOf, when, who } from "../words";
import { stateGlyph } from "./Activity";
import { ChooseAddress, opensAtHome } from "./Address";

export function ChangePage({ id }: { id: number }) {
  const { status } = useTrine();
  const { data: c, error } = useAsk("change", { id });
  const [told, setTold] = useState<ToldText | null>(null);
  if (!c)
    return error ? (
      <p>
        <Says>{error.message}</Says>
      </p>
    ) : (
      <p className="mute">Loading…</p>
    );
  const waiting = c.state === "waiting";
  const app = status.apps.find((a) => a.name === c.app);
  const approved = ({ told }: Change) => {
    setTold(told ?? null);
    if (told) scrollTo(0, 0);
  };
  return (
    <>
      <Back to={waiting ? "/" : "/activity"}>{waiting ? "Home" : "Activity"}</Back>
      <section className="hero">
        {c.app ? <AppIcon name={c.app} size={84} /> : <Logo size={84} />}
        <div>
          <h1>
            {c.title}
            {waiting && "?"}
          </h1>
          <p>
            <span>
              <By by={c.by} /> {waiting ? "asked" : ""} {when(c.created)}
            </span>
            {!waiting && (
              <span className={"state " + c.state}>
                <Glyph d={stateGlyph[c.state]} size={16} /> {stateWord[c.state]}
              </span>
            )}
          </p>
        </div>
        {!waiting && app && (
          <div className="controls">
            <a className="btn outline" href={appLink(app.name)}>
              Go to the app
            </a>
          </div>
        )}
      </section>
      {told && <Told action={c.action} told={told} done={() => setTold(null)} />}
      {waiting ? <Decide key={c.id} change={c} approved={approved} /> : <Record change={c} />}
      <TheFile change={c} />
    </>
  );
}

/** What Trine worked out comes first. What the agent says comes after it and looks different. */
type Deciding = { change: Change; approved: (now: Change) => void };
function Decide({ change: c, approved }: Deciding) {
  const { status } = useTrine();
  const [firstDigest] = useState(c.preview.review?.digest);
  const { needs_approval: why, effects, undoable, warning } = c.preview;
  return (
    <div className="two decide">
      <div className="stack">
        <section>
          <h2>If you approve</h2>
          {firstDigest !== c.preview.review?.digest && <Problem>The app changed in the meantime, so this does something else now. Look at it again.</Problem>}
          <Effects effects={effects} />
          {c.action.do === "invite" && !opensAtHome(status.address) && (
            <div>
              <ChooseAddress>Open it to everyone at home</ChooseAddress>
            </div>
          )}
          <p className={undoable ? "mute" : "problem"}>{undoable ? "You can undo it afterwards." : "This can’t be undone."}</p>
        </section>
        {warning && (
          <section className="needs-you">
            <h3>Before you approve</h3>
            <p>
              <Says>{warning}</Says>
            </p>
          </section>
        )}
        {why.length > 0 && (
          <section className="needs-you">
            <h3>Why it’s up to you</h3>
            <ul>
              {why.map((w) => (
                <li key={w}>
                  <Says>{w}</Says>
                </li>
              ))}
            </ul>
          </section>
        )}
        <Reason change={c} />
      </div>
      <Decision key={c.preview.review?.digest} change={c} approved={approved} />
    </div>
  );
}
const Effects = ({ effects }: { effects: string[] }) => (
  <ul className="effects">
    {effects.map((e) => (
      <li key={e}>
        <Glyph d="M4 10h11M11 5.500l4.500 4.500-4.500 4.500" />
        <span>
          <Says>{e}</Says>
        </span>
      </li>
    ))}
  </ul>
);
function Reason({ change: c }: { change: Change }) {
  if (c.by.is !== "agent" || !c.reason) return null;
  return (
    <section>
      <Quote from={c.by.name + " says"}>{c.reason}</Quote>
      {c.state === "waiting" && <small>These are the agent’s own words. Trine doesn’t check them.</small>}
    </section>
  );
}
function Decision({ change: c, approved }: Deciding) {
  const { show, follow, say } = useTrine();
  const asks = Object.entries(c.preview.asks);
  const [values, setValues] = useState<Record<string, string>>({});
  const [sending, setSending] = useState(false);
  const [error, setError] = useState("");
  const review = c.preview.review;
  const phrase = review?.confirm_text;
  const [confirmation, type] = useState("");
  const [code, enter] = useState("");
  // On a connected device the owner's finger says it, on this very description. Elsewhere it takes their authenticator.
  const byFinger = !!way.signer && review?.risk_tier === "t3";
  const byCode = !byFinger && !!review?.requires_totp;
  const [sign, setSign] = useState<(() => Promise<Signed>) | null>(null);
  const [kept, setKept] = useState(false);
  useEffect(() => {
    if (byFinger) void way.signer!(c.id, review.digest).then((sign) => setSign(() => sign));
  }, [byFinger, c.id, review?.digest]);
  const ready =
    asks.every(([name]) => values[name]) && (!phrase || confirmation.trim().toLowerCase() === phrase) && (!byCode || !!code) && (!byFinger || !!sign);
  return (
    <form
      className="decision"
      autoComplete="off"
      aria-label="Your decision"
      onSubmit={async (e) => {
        e.preventDefault();
        if (sending || !ready) return;
        setSending(true);
        setError("");
        setKept(false);
        try {
          enter("");
          // First, because a browser only asks for the finger straight from the owner's tap.
          const signed = byFinger ? await sign!() : undefined;
          const now = await ask("change", {
            op: "approve",
            id: c.id,
            digest: review?.digest,
            confirm_text: phrase ? confirmation : undefined,
            owner_code: code || undefined,
            signed,
            secrets: Object.fromEntries(asks.map(([name]) => [name, values[name]])),
          });
          approved(now);
          void refresh();
          if (now.state === "waiting") {
            setSending(false);
          } else if (!now.told) follow(c.id);
        } catch (e) {
          if ((e as Error).name === "NotAllowedError") setKept(true);
          else setError((e as Error).message);
          setSending(false);
        }
      }}
    >
      <h2>Your decision</h2>
      {review && <p>{review.reasons.join(" ")}</p>}
      {phrase && (
        <Field
          label={
            <>
              Type <code>{phrase}</code> to confirm
            </>
          }
        >
          <Input autoComplete="off" autoCapitalize="none" required value={confirmation} onChange={(e) => type(e.target.value)} />
        </Field>
      )}
      {byCode && (
        <Field label="Owner authenticator or single-use recovery code">
          <Input type="password" autoComplete="one-time-code" required value={code} onChange={(e) => enter(e.target.value)} />
        </Field>
      )}
      {asks.length > 0 && (
        <p className="mute">
          {asks.length === 1 ? "It needs a value that only you have." : "It needs values that only you have."} Agents never see what you type here. Never enter
          your Trine password.
        </p>
      )}
      {asks.map(([name, about]) => (
        <div key={name} className="asked">
          {c.app && <Quote from="The app’s file asks for">{about || name}</Quote>}
          <Password
            label={c.app ? <code>{name}</code> : capital(name.replaceAll("_", " "))}
            hint={!c.app && <Says>{about}</Says>}
            autoComplete="new-password"
            required
            value={values[name] ?? ""}
            onChange={(e) => setValues({ ...values, [name]: e.target.value })}
          />
        </div>
      ))}
      {byFinger && <p className="mute">This device then asks for your fingerprint, face or screen lock.</p>}
      <Problem>{error}</Problem>
      <div role="status">{kept && <p>Nothing was approved. The change still waits for you.</p>}</div>
      <div className="actions">
        <Button type="submit" kind="primary" className={c.preview.undoable ? "" : "destructive"} disabled={sending || !ready}>
          {sending ? "Approving…" : "Approve"}
        </Button>
        <Button kind="outline" disabled={sending} onClick={() => show(<Reject change={c} said={() => say("Rejected. Nothing was changed.")} />)}>
          Reject
        </Button>
      </div>
    </form>
  );
}
function Reject({ change: c, said }: { change: Change; said: () => void }) {
  const [note, setNote] = useState("");
  return (
    <Question
      title={"Reject this change?"}
      body={c.by.is === "agent" ? "Nothing happens, and " + who(c.by) + " sees your note." : "Nothing happens."}
      word="Reject"
      run={async () => {
        await ask("change", { op: "reject", id: c.id, why: note.trim() });
        void refresh();
        said();
      }}
    >
      <Field label="Note" hint="Optional. For example, what to do instead.">
        <textarea className="prose" rows={3} maxLength={500} value={note} onChange={(e) => setNote(e.target.value)} />
      </Field>
    </Question>
  );
}

function Record({ change: c }: { change: Change }) {
  const { show, status } = useTrine();
  const undo = c.can_undo && (
    <Button kind="outline" onClick={() => show(<Undo change={c} />)}>
      <Glyph d={glyphs.undo} size={16} />
      Undo this
    </Button>
  );
  const lines: ReactNode[] = [];
  if (c.undoes)
    lines.push(
      <>
        This undid <a href={link("changes", c.undoes)}>an earlier change</a>.
      </>,
    );
  if (c.undone_by)
    lines.push(
      <>
        It was <a href={link("changes", c.undone_by)}>undone later</a>.
      </>,
    );
  return (
    <>
      <div className="two">
        <section>
          <h2>{c.state === "running" ? "What’s happening" : "What happened"}</h2>
          {c.preview.review && (
            <p>
              <Says>{c.preview.review.reasons.join(" ")}</Says>
            </p>
          )}
          {c.preview.review?.delegated_by && (
            <p>
              Authorized by <Says>{c.preview.review.delegated_by}</Says>
            </p>
          )}
          <Steps change={c} />
          {lines.map((l, i) => (
            <p key={i}>{l}</p>
          ))}
          {undo && <div>{undo}</div>}
        </section>
        <div className="stack">
          <section>
            <h2>{c.state === "rejected" ? "What it would have done" : "What it set out to do"}</h2>
            <Effects effects={c.preview.effects} />
          </section>
          <Reason change={c} />
        </div>
      </div>
      {c.state === "failed" && c.app && !folderName(c.app) && (
        <section className="needs-you">
          <h3>This needs a look</h3>
          <p>
            {titleOf(c.app, status)} may not be working. Read <a href={appLink(c.app, "logs")}>its logs</a>, or go back to{" "}
            <a href={appLink(c.app, "copies")}>an earlier copy</a>.
          </p>
        </section>
      )}
    </>
  );
}
export function Steps({ change: c }: { change: Change }) {
  if (!c.steps.length) return <p className="mute">{c.state === "running" ? "Starting…" : "Nothing was changed."}</p>;
  return (
    <ol className={"steps " + c.state} aria-live={c.state === "running" ? "polite" : undefined}>
      {c.steps.map((s, i) => (
        <li key={i}>
          <span>
            <Says>{s.text}</Says>
          </span>
          <time dateTime={new Date(s.at * 1000).toISOString()}>{new Date(s.at * 1000).toLocaleTimeString("en-GB")}</time>
        </li>
      ))}
    </ol>
  );
}
export function Undo({ change: c }: { change: Change }) {
  const { change, status } = useTrine();
  return (
    <Question
      title="Undo this change?"
      icon={c.app && <AppIcon name={c.app} size={48} />}
      body={
        c.app
          ? `${titleOf(c.app, status)} goes back to how it was before ${when(c.created)}, with the data it had then. The data it has now is copied first, so you can undo this too.`
          : `This goes back to how it was before ${when(c.created)}. You can undo that too.`
      }
      word="Undo"
      run={() => change({ do: "undo", id: c.id })}
    />
  );
}
function TheFile({ change: c }: { change: Change }) {
  if (c.action.do === "plan") {
    return (
      <section>
        <h2>Plan steps</h2>
        {c.action.actions.map((action, index) => {
          const child = c.children?.[index];
          const scope = "app" in action ? action.app : action.do === "undo" ? "change " + action.id : "";
          return (
            <div className="stack tight" key={index}>
              <h3>
                {index + 1}. {action.do} {scope}
              </h3>
              {action.do === "apply" && <FileText file={action.file} label={"Proposed app file for step " + (index + 1)} />}
              {child ? <a href={link("changes", child)}>View change {child}</a> : <p className="mute">Not started</p>}
            </div>
          );
        })}
      </section>
    );
  }
  if (c.action.do !== "apply") return null;
  const fresh = c.before === null;
  return (
    <section>
      <h2>{fresh ? "The app’s file" : c.state === "done" ? "What changed in the app’s file" : "What changes in the app’s file"}</h2>
      {c.before === c.action.file ? (
        <p className="mute">The file stays the same.</p>
      ) : (
        <FileText before={c.before} file={c.action.file} label={fresh ? "The app’s file" : "Changes in the app’s file"} />
      )}
    </section>
  );
}
