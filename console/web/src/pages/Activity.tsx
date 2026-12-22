import { glyphs } from "../art";
import { describe, when } from "../model";
import { useConsole } from "../state";
import { Glyph } from "../ui";

export function Activity() {
  const { data } = useConsole();
  const { task } = data;
  return (
    <>
      <section className="title">
        <div>
          <h1>Activity</h1>
        </div>
      </section>
      {task && !data.working && (
        <section className={task.phase === "failed" ? "needs-you" : "note"}>
          <span>
            <strong>{task.phase === "failed" ? "Last change failed." : "Last change."}</strong> {task.message} <span className="mute">{when(task.at * 1000)}</span>
          </span>
        </section>
      )}
      <section className="narrow">
        {!data.events.length && <p className="mute">What you and Trine do shows up here.</p>}
        <div>
          {data.events.map((e, i) => {
            const { ok, who, what } = describe(e);
            return (
              <div key={i} className={"line event " + (ok ? "ok" : "bad")}>
                <Glyph d={ok ? glyphs.check : glyphs.alert} size={20} />
                <span>
                  <strong>{who}</strong> {what}
                </span>
                <time>{when(e.at * 1000)}</time>
              </div>
            );
          })}
        </div>
        <p className="mute">Shows the latest 40 actions.</p>
      </section>
    </>
  );
}
