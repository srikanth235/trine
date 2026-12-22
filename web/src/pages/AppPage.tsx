import { useEffect, useRef, useState } from "react";
import { NotFound, ask, type App, type AppDetail, type Change, type Copy } from "../api";
import { glyphs } from "../art";
import { link, useRoute } from "../route";
import { useAsk, useTrine } from "../state";
import {
  AppIcon,
  Back,
  Button,
  CopyButton,
  Facts,
  Field,
  FileText,
  Glyph,
  HealthWord,
  Input,
  Meter,
  OpenApp,
  Question,
  Quote,
  Tell,
  Website,
  appLink,
  Says,
} from "../ui";
import { called, capital, headline, list, plainly, when, written } from "../words";
import { ChangeList } from "./Activity";
import { Steps, Undo } from "./ChangePage";

const tabs = [
  ["", "Overview"],
  ["logs", "Logs"],
  ["copies", "Copies"],
  ["history", "History"],
  ["file", "File"],
];
export function AppPage({ name }: { name: string }) {
  const { status } = useTrine();
  const [, , wanted = ""] = useRoute();
  const { data, error } = useAsk("app", { app: name }, 3000);
  const app = status.apps.find((a) => a.name === name) ?? data?.app;
  if (error instanceof NotFound || !app)
    return error ? (
      <section className="title">
        <div>
          <h1>No app is called {plainly(name.slice(0, 40))}</h1>
          <p>
            It may have been erased. <a href={link("activity", name)}>See what happened to it</a>
          </p>
        </div>
      </section>
    ) : (
      <p className="mute">Loading…</p>
    );
  const removed = app.health === "removed";
  const tab = tabs.some(([t]) => t === wanted) ? wanted : "";
  return (
    <>
      <Back to="/">Home</Back>
      <section className="hero">
        <AppIcon name={name} size={84} />
        <div>
          <h1>{app.title}</h1>
          <p>
            <HealthWord app={app} /> {called(app) !== app.title && <code>{app.name}</code>} <span>“{app.about}”</span>
          </p>
        </div>
        <Controls app={app} />
      </section>
      <nav className="tabs" aria-label={called(app)}>
        {tabs.map(([t, word]) => (
          <a key={t} href={appLink(name, t)} aria-current={t === tab ? "page" : undefined}>
            {word}
          </a>
        ))}
      </nav>
      {app.change !== null && <Progress id={app.change} />}
      {tab === "" && (removed ? <Removed app={app} copies={data?.copies ?? []} /> : data && <Overview detail={data} app={app} />)}
      {tab === "logs" && <Logs name={name} />}
      {tab === "copies" && data && <Copies app={app} copies={data.copies} />}
      {tab === "history" && <History name={name} />}
      {tab === "file" && data && (
        <section>
          <p className="mute">This file is all Trine knows about the app. To change it, ask your agent.</p>
          <FileText file={data.file} label={called(app) + "’s file"} />
        </section>
      )}
    </>
  );
}
function Controls({ app }: { app: App }) {
  const { change, show, lost, setNotice } = useTrine();
  const busy = app.change !== null || lost !== null;
  if (app.health === "removed") return null;
  if (app.health === "stopped" || app.health === "down")
    return (
      <div className="controls">
        <Button kind="primary" disabled={busy} onClick={() => void change({ do: "start", app: app.name }).catch((e: Error) => setNotice({ text: e.message }))}>
          Start
        </Button>
      </div>
    );
  const confirm = (verb: "restart" | "stop", title: string, body: string) =>
    show(
      <Question
        title={title}
        icon={<AppIcon name={app.name} size={48} />}
        body={body}
        word={verb === "stop" ? "Stop" : "Restart"}
        run={() => change({ do: verb, app: app.name })}
      />,
    );
  return (
    <div className="controls">
      <Button
        kind="icon"
        title="Restart"
        aria-label={"Restart " + called(app)}
        disabled={busy}
        onClick={() => confirm("restart", "Restart " + called(app) + "?", "It’s away for a moment. Its data stays as it is.")}
      >
        <Glyph d={glyphs.restart} size={17} />
      </Button>
      <Button
        kind="icon"
        title="Stop"
        aria-label={"Stop " + called(app)}
        disabled={busy}
        onClick={() =>
          confirm("stop", "Stop " + called(app) + "?", "It stays stopped until someone starts it, also after the server restarts. Its data is kept.")
        }
      >
        <Glyph d={glyphs.stop} size={17} />
      </Button>
      <OpenApp app={app} kind="primary" />
    </div>
  );
}
function Progress({ id }: { id: number }) {
  const { status } = useTrine();
  const { data: c } = useAsk("change", { id }, 1000);
  if (!c || c.state !== "running") return null;
  return (
    <section className="working">
      <h2>{headline(c, status.apps.find((a) => a.name === c.app)?.title ?? "")}</h2>
      <Steps change={c} />
    </section>
  );
}

function Overview({ detail, app }: { detail: AppDetail; app: App }) {
  const { status } = useTrine();
  const { manifest: m, services, secrets } = detail;
  const problems = status.problems.filter((p) => p.app === app.name);
  const { outbound = [], uses = [], provides = {} } = m.network;
  const reaches = [
    ...(outbound.includes("https") ? ["any website"] : []),
    ...outbound.filter((o) => o !== "https"),
    ...uses.map((u) => u + " from another app"),
  ];
  return (
    <>
      {problems.length > 0 && (
        <section className="needs-you">
          {problems.map((p) => (
            <p key={p.text}>
              <strong>
                <Says>{p.text}</Says>
              </strong>
            </p>
          ))}
          <p>
            <a href={appLink(app.name, "logs")}>The logs</a> may say why. If it worked before, <a href={appLink(app.name, "history")}>undo what changed</a> or
            restore <a href={appLink(app.name, "copies")}>a copy</a>.
          </p>
          <Tell>{"The app " + app.name + " on my Trine server has a problem. Find out why and fix it."}</Tell>
        </section>
      )}
      {m.first_use && (
        <section>
          <h2>The first time</h2>
          <Quote from="The app’s file says">{m.first_use}</Quote>
        </section>
      )}
      <div className="two">
        <div className="stack">
          <section>
            <h2>Now</h2>
            {app.memory ? <Meter label="Memory" use={app.memory} /> : <p className="mute">It isn’t running, so there’s no memory to show.</p>}
            {app.disk && <Meter label="Disk" use={app.disk} />}
          </section>
          <section>
            <h2>Services</h2>
            <div>
              {Object.entries(m.services).map(([name, s]) => {
                const now = services.find((v) => v.name === name);
                return (
                  <div key={name} className="line">
                    <span>
                      <strong>{name}</strong>
                      <code>{s.image}</code>
                    </span>
                    <small>
                      {!now?.running ? "Not running" : now.ready ? "Running" : "Starting"}
                      {!!now?.restarts && ", restarted " + (now.restarts === 1 ? "once" : now.restarts + " times")}
                    </small>
                  </div>
                );
              })}
            </div>
          </section>
        </div>
        <div className="stack">
          <section>
            <h2>About</h2>
            <Facts
              rows={[
                ["Version", app.version],
                [
                  "Address",
                  app.url ? (
                    <a href={app.url} target="_blank" rel="noopener noreferrer">
                      {app.url.replace(/^https?:\/\//, "")}
                    </a>
                  ) : (
                    "It has no web page"
                  ),
                ],
                ["May reach", reaches.length ? list(reaches) : "Nothing outside itself"],
                ...(Object.keys(provides).length ? ([["Offers to apps", list(Object.keys(provides))]] as [string, string][]) : []),
                ["Limits", written(m.memory) + " of memory, " + written(m.disk) + " of disk"],
                ...(m.website ? ([["Website", <Website address={m.website} />]] as [string, React.ReactNode][]) : []),
              ]}
            />
          </section>
          {Object.keys(secrets).length > 0 && (
            <section>
              <h2>Secrets</h2>
              <div>
                {Object.entries(secrets).map(([name, set]) => (
                  <Secret key={name} app={app.name} name={name} set={set} about={m.secrets?.[name]?.about} />
                ))}
              </div>
              <small>Agents can’t see these values.</small>
            </section>
          )}
        </div>
      </div>
      <section>
        <h2>Remove</h2>
        <div className="between">
          <p className="mute">It stops, and its data is kept. You can undo it.</p>
          <RemoveButton app={app} />
        </div>
      </section>
    </>
  );
}
function RemoveButton({ app }: { app: App }) {
  const { show, change } = useTrine();
  return (
    <Button
      kind="danger"
      className="outline"
      disabled={app.change !== null}
      onClick={() =>
        show(
          <Question
            title={"Remove " + called(app) + "?"}
            icon={<AppIcon name={app.name} size={48} />}
            body="It stops, and nobody can open it any more. Its data is kept, so you can bring it back."
            word="Remove"
            danger
            run={() => change({ do: "remove", app: app.name })}
          />,
        )
      }
    >
      Remove
    </Button>
  );
}
function Secret({ app, name, set, about }: { app: string; name: string; set: boolean; about?: string }) {
  const [value, setValue] = useState<string | null>(null);
  const [error, setError] = useState("");
  const { show, change } = useTrine();
  const reveal = async () => (await ask("reveal", { app, secret: name })).value;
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
      {set ? (
        <>
          <Button
            aria-label={(value === null ? "Reveal " : "Hide ") + name}
            onClick={async () => {
              setError("");
              if (value !== null) return setValue(null);
              try {
                setValue(await reveal());
              } catch (e) {
                setError((e as Error).message);
              }
            }}
          >
            {value === null ? "Reveal" : "Hide"}
          </Button>
          <CopyButton text={reveal} label={"Copy " + name} />
        </>
      ) : (
        <small>Not set</small>
      )}
      <Button
        aria-label={"Change " + name}
        onClick={() => show(<SetSecret app={app} name={name} run={(value) => change({ do: "set_secret", app, secret: name, value })} />)}
      >
        {set ? "Change" : "Set"}
      </Button>
    </div>
  );
}
function SetSecret({ app, name, run }: { app: string; name: string; run: (value: string) => Promise<unknown> }) {
  const [value, setValue] = useState("");
  return (
    <Question
      title={"Change " + name}
      icon={<AppIcon name={app} size={48} />}
      body="The app restarts with the new value. Some apps also need it changed inside."
      word="Change"
      ready={!!value}
      run={() => run(value)}
    >
      <Field label="New value">
        <Input type="password" autoComplete="new-password" autoFocus required value={value} onChange={(e) => setValue(e.target.value)} />
      </Field>
    </Question>
  );
}

function Removed({ app, copies }: { app: App; copies: Copy[] }) {
  const { show } = useTrine();
  const { data } = useAsk("changes", { app: app.name, limit: 50 });
  const removal = data?.changes.find((c) => c.action.do === "remove" && c.state === "done" && c.can_undo);
  return (
    <section className="narrow">
      <h2>It’s removed, and its data is kept</h2>
      <p className="mute">Bring it back as it was, or erase it to free its space.</p>
      <div className="actions">
        {removal && (
          <Button kind="primary" onClick={() => show(<Undo change={removal} />)}>
            Bring it back
          </Button>
        )}
        <Button kind="danger" className="outline" disabled={app.change !== null} onClick={() => show(<Erase app={app} backedUp={copies.some((c) => c.kept === "backup")} />)}>
          Erase for good
        </Button>
      </div>
    </section>
  );
}
function Erase({ app, backedUp }: { app: App; backedUp: boolean }) {
  const { change } = useTrine();
  const [typed, setTyped] = useState("");
  const [backup, setBackup] = useState(false);
  return (
    <Question
      title={"Erase " + called(app) + " for good?"}
      icon={<AppIcon name={app.name} size={48} />}
      body="Its data and all copies on this server are deleted. This can’t be undone."
      word="Erase"
      danger
      ready={typed.trim() === app.name}
      run={() => change({ do: "erase", app: app.name, backup })}
    >
      <Field
        label={
          <span>
            Type <code>{app.name}</code> to confirm
          </span>
        }
      >
        <Input autoFocus value={typed} onChange={(e) => setTyped(e.target.value)} />
      </Field>
      {backedUp && (
        <label className="tick">
          <input type="checkbox" checked={backup} onChange={(e) => setBackup(e.target.checked)} />
          Also delete what the backup has of it
        </label>
      )}
    </Question>
  );
}

function Logs({ name }: { name: string }) {
  const { data, error } = useAsk("logs", { app: name, lines: 300 }, 3000);
  const box = useRef<HTMLDivElement>(null);
  const atEnd = useRef(true);
  // Follows new lines, unless the reader scrolled up.
  useEffect(() => {
    if (box.current && atEnd.current) box.current.scrollTop = box.current.scrollHeight;
  }, [data]);
  if (error)
    return (
      <p>
        <Says>{error.message}</Says>
      </p>
    );
  return (
    <section>
      <div
        ref={box}
        className="logs"
        role="region"
        aria-label="Logs, newest last"
        tabIndex={0}
        onScroll={(e) => {
          const b = e.currentTarget;
          atEnd.current = b.scrollHeight - b.scrollTop - b.clientHeight < 40;
        }}
      >
        {!data ? "Loading…" : !data.lines.length && "It hasn’t said anything yet."}
        {data?.lines.map((l, i) => (
          <div key={i}>
            <time dateTime={new Date(l.at * 1000).toISOString()}>{new Date(l.at * 1000).toLocaleTimeString("en-GB")}</time>
            {l.service && <b>{l.service}</b>}
            <span>{plainly(l.text)}</span>
          </div>
        ))}
      </div>
      <small>The latest lines. Known secrets are left out.</small>
    </section>
  );
}
function Copies({ app, copies }: { app: App; copies: Copy[] }) {
  const { show, change } = useTrine();
  const { data } = useAsk("changes", { app: app.name, limit: 50 });
  const why = (c: Change | undefined) =>
    c
      ? "Before: " +
        headline({ ...c, state: "waiting" }, called(app))
          .toLowerCase()
          .replace(called(app).toLowerCase(), called(app))
      : "Before a change";
  return (
    <section className="narrow">
      <p className="mute">
        {copies.length
          ? "Restoring takes the app and its data back to that moment. What it has now is copied first."
          : "There are no copies yet. Trine makes one before each change that touches the app’s data."}
      </p>
      <div>
        {copies.map((c) => (
          <div key={c.id} className="line">
            <span>
              <strong>{capital(when(c.at))}</strong>
              <small>
                {c.kept === "backup" ? "In your backup" : why(data?.changes.find((x) => x.id === c.change))}, version {c.version}
              </small>
            </span>
            <Button
              disabled={app.change !== null}
              aria-label={"Restore the copy from " + when(c.at)}
              onClick={() =>
                show(
                  <Question
                    title={"Restore " + called(app) + "?"}
                    icon={<AppIcon name={app.name} size={48} />}
                    body={"It goes back to how it was " + when(c.at) + ". What it saved since then is set aside in a new copy, so you can undo this."}
                    word="Restore"
                    run={() => change({ do: "restore", app: app.name, copy: c.id })}
                  />,
                )
              }
            >
              Restore
            </Button>
          </div>
        ))}
      </div>
    </section>
  );
}
function History({ name }: { name: string }) {
  const { data } = useAsk("changes", { app: name, limit: 20 });
  return (
    <section className="narrow">
      {data && <ChangeList changes={data.changes} />}
      <div>
        <a href={link("activity", name)}>See all of it in Activity</a>
      </div>
    </section>
  );
}
