// The times Trine woke the owner's agent.
import type { Run } from "./api";
import { link } from "./route";
import { useTrine } from "./state";
import { AppIcon, Logo, Says } from "./ui";
import { capital, titleOf, when } from "./words";

export function Runs({ runs }: { runs: Run[] }) {
  const { status } = useTrine();
  return (
    <ul className="runs">
      {runs.map((run) => (
        <li key={run.id}>
          {run.app ? <AppIcon name={run.app} size={32} /> : <Logo size={32} />}
          <div>
            <strong>
              {run.ended === null ? "Your agent is looking" : "Trine woke your agent"}
              {run.app && ": " + titleOf(run.app, status)}
            </strong>
            <small>
              {capital(when(run.started))}. <Says>{run.why}</Says> {run.outcome && <Says>{run.outcome}</Says>}
            </small>
            {run.words && (
              <figure className="quote">
                <figcaption>Your agent’s words, not Trine’s:</figcaption>
                <blockquote>
                  <Says>{run.words}</Says>
                </blockquote>
              </figure>
            )}
            {run.changes.length > 0 && (
              <small>
                {run.changes.map((id) => (
                  <a key={id} href={link("changes", id)}>
                    Change {id}
                  </a>
                ))}
              </small>
            )}
          </div>
        </li>
      ))}
    </ul>
  );
}
