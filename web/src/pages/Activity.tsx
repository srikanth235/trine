import { useState } from "react";
import type { Change } from "../api";
import { glyphs } from "../art";
import { go, link } from "../route";
import { useAsk, useTrine } from "../state";
import { AppIcon, Button, By, Glyph, Logo, Says } from "../ui";
import { capital, headline, stateWord, titleOf, when } from "../words";
import { Runs } from "../runs";

const PAGE = 30;
export function Activity({ app }: { app?: string }) {
  const { status } = useTrine();
  const [pages, setPages] = useState<(number | undefined)[]>([undefined]);
  const runs = status.runs.filter((r) => !app || r.app === app);
  return (
    <>
      <section className="title">
        <div>
          <h1>Activity</h1>
          <p>Everything that changed on this server, and who did it.</p>
        </div>
        <label className="pick">
          <span className="sr">Show changes to</span>
          <select value={app ?? ""} onChange={(e) => go(link("activity", e.target.value))}>
            <option value="">All apps</option>
            {app && !status.apps.some((a) => a.name === app) && <option value={app}>{app}</option>}
            {status.apps.map((a) => (
              <option key={a.name} value={a.name}>
                {a.title}
              </option>
            ))}
          </select>
        </label>
      </section>
      {runs.length > 0 && (
        <section className="narrow">
          <h2>When Trine woke your agent</h2>
          <Runs runs={runs} />
        </section>
      )}
      <section className="narrow">
        {pages.map((before, i) => (
          <Older key={before ?? "new"} app={app} before={before} more={i === pages.length - 1 ? (id) => setPages([...pages, id]) : undefined} />
        ))}
      </section>
    </>
  );
}
function Older({ app, before, more }: { app?: string; before?: number; more?: (before: number) => void }) {
  const { data, error } = useAsk("changes", { app, before, limit: PAGE });
  if (error)
    return (
      <p>
        <Says>{error.message}</Says>
      </p>
    );
  if (!data) return <p className="mute">Loading…</p>;
  if (!data.changes.length) return before ? null : <p className="mute">Nothing has changed yet.</p>;
  return (
    <>
      <ChangeList changes={data.changes} />
      {more && data.changes.length === PAGE && (
        <div>
          <Button onClick={() => more(data.changes.at(-1)!.id)}>Show older</Button>
        </div>
      )}
    </>
  );
}
export function ChangeList({ changes }: { changes: Change[] }) {
  const { status } = useTrine();
  return (
    <ul className="changes">
      {changes.map((c) => (
        <li key={c.id}>
          <a className={"line event " + c.state} href={link("changes", c.id)}>
            {c.app ? <AppIcon name={c.app} size={32} /> : <Logo size={32} />}
            <span>
              <strong>{headline(c, titleOf(c.app, status))}</strong>
              <small>
                <By by={c.by} />
                {c.undone_by ? <span>Undone later</span> : c.state !== "done" && <span className={"state " + c.state}>{stateWord[c.state]}</span>}
              </small>
            </span>
            <time dateTime={new Date(c.created * 1000).toISOString()}>{capital(when(c.created))}</time>
            <Glyph d="M8 5l5 5-5 5" size={16} />
          </a>
        </li>
      ))}
    </ul>
  );
}
export const stateGlyph = {
  waiting: glyphs.clock,
  running: glyphs.clock,
  done: glyphs.check,
  rolled_back: glyphs.undo,
  failed: glyphs.alert,
  rejected: glyphs.close,
};
