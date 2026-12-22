import { useAsk, useTrine } from "../state";
import type { App, Change } from "../api";
import { glyphs } from "../art";
import { AppIcon, By, Glyph, HealthWord, Meter, OpenApp, Tell, appLink, Says } from "../ui";
import { capital, count, headline, list, titleOf, when } from "../words";
import { link } from "../route";
import { ChangeList } from "./Activity";
import { Runs } from "../runs";

export function Home() {
  const { status } = useTrine();
  const { waiting, problems } = status;
  const apps = status.apps.filter((a) => a.health !== "removed");
  // Those of the last day. Activity has the older ones.
  const woken = status.runs.filter((r) => r.ended === null || Date.now() / 1000 - r.ended < 86400).slice(0, 3);
  const { data } = useAsk("changes", { limit: 8 });
  const recent = data?.changes.filter((c) => c.state !== "waiting").slice(0, 6) ?? [];
  return (
    <>
      <section className="title">
        <div>
          <h1>{verdict(problems.length, waiting.length, apps)}</h1>
          <p>{summary(apps)}</p>
        </div>
      </section>
      {waiting.length > 0 && (
        <section>
          <h2>Waiting for you</h2>
          <div className="cards">
            {waiting.map((c) => (
              <Waiting key={c.id} change={c} />
            ))}
          </div>
        </section>
      )}
      {problems.length > 0 && (
        <section>
          <h2>{problems.length === 1 ? "The problem" : "The problems"}</h2>
          {problems.map((p) => (
            <div key={(p.app ?? "") + p.text} className="trouble">
              {p.app && <AppIcon name={p.app} size={44} />}
              <div>
                <strong>{p.app ? titleOf(p.app, status) : "The server"}</strong>
                <p>
                  <Says>{p.text}</Says>
                </p>
                <small>Since {when(p.since)}</small>
              </div>
              {p.app && (
                <a className="btn outline" href={appLink(p.app)} aria-label={"Look at it: " + titleOf(p.app, status)}>
                  Look at it
                </a>
              )}
              <Tell>
                {p.app ? "The app " + p.app + " on my Trine server has a problem. Find out why and fix it." : "Check my Trine server. It reports a problem."}
              </Tell>
            </div>
          ))}
        </section>
      )}
      {woken.length > 0 && (
        <section>
          <h2>Your agent</h2>
          <Runs runs={woken} />
        </section>
      )}
      <section>
        <div className="between">
          <h2>Apps</h2>
          {apps.length > 0 && <a href="/catalog">Add another</a>}
        </div>
        {apps.length > 0 ? (
          <div className="shelf">
            {apps.map((a) => (
              <AppLine key={a.name} app={a} />
            ))}
          </div>
        ) : (
          <>
            <p className="mute">
              Tell your agent what you’d like to host, or pick something from <a href="/catalog">the catalog</a>. If no agent is connected yet,{" "}
              <a href="/agents">connect one</a> first.
            </p>
            <Tell label="For example">Install a feed reader on my Trine server.</Tell>
          </>
        )}
      </section>
      {recent.length > 0 && (
        <section>
          <div className="between">
            <h2>Lately</h2>
            <a href="/activity">All activity</a>
          </div>
          <ChangeList changes={recent} />
        </section>
      )}
      <section>
        <h2>The server</h2>
        <div className="two">
          <Meter label="Memory" use={status.memory} />
          <Meter label="Disk" use={status.disk} />
        </div>
        <Backup />
        {status.notify_failed && (
          <p className="backup warn">
            <Glyph d={glyphs.alert} />
            <span>
              A message to you couldn’t be sent. <Says>{status.notify_failed}</Says>
            </span>
          </p>
        )}
      </section>
    </>
  );
}
function verdict(problems: number, waiting: number, apps: App[]) {
  const decide = waiting ? capital(count(waiting, "change")) + (waiting === 1 ? " is" : " are") + " waiting for you." : "";
  if (problems) return capital(count(problems, "thing")) + (problems === 1 ? " needs" : " need") + " a look. " + decide;
  return (apps.length || waiting ? "All is well. " : "Ready for your first app. ") + decide;
}
function summary(apps: App[]) {
  if (!apps.length) return "Nothing is installed yet.";
  const running = apps.filter((a) => a.health === "healthy").length;
  if (running === apps.length) return running === 1 ? "Your app is running." : "All " + count(running, "app") + " are running.";
  return running + " of " + apps.length + " apps are running.";
}
function Waiting({ change }: { change: Change }) {
  return (
    <a className="card waiting" href={link("changes", change.id)}>
      {change.app && <AppIcon name={change.app} size={44} />}
      <span>
        <strong>{headline(change, change.app ?? "")}</strong>
        <small>
          <By by={change.by} /> asked {when(change.created)}
        </small>
        {change.preview.effects[0] && (
          <p>
            <Says>{change.preview.effects[0]}</Says>
          </p>
        )}
      </span>
      <span className="btn primary">Decide</span>
    </a>
  );
}
function AppLine({ app }: { app: App }) {
  return (
    <div className="line">
      <a className="identity" href={appLink(app.name)}>
        <AppIcon name={app.name} size={54} />
        <span>
          <strong>{app.title}</strong>
          <small>{app.about}</small>
          <HealthWord app={app} />
        </span>
      </a>
      <OpenApp app={app} />
    </div>
  );
}
function Backup() {
  const { backup, apps } = useTrine().status;
  if (!backup) return <p className="mute">Copies of your apps are kept on this server only. They don’t help if its disk breaks.</p>;
  const skipped = Object.entries(backup.skipped).map(([name, why]) => (apps.find((a) => a.name === name)?.title ?? name) + ": " + why);
  return (
    <p className={"backup " + (skipped.length ? "warn" : "mute")}>
      <Glyph d={skipped.length ? glyphs.alert : glyphs.clock} />
      <span>
        {backup.last_good ? "Last backup " + when(backup.last_good) + "." : "No backup yet."} {backup.next && "The next one is " + when(backup.next) + "."}
        {skipped.length > 0 && " Left out: " + list(skipped)}
      </span>
    </p>
  );
}
