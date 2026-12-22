import { useState } from "react";
import type { VM } from "../api";
import { BlankDialog, ReattachDialog, VersionDialog } from "../dialogs";
import { SLOTS, change, installed, kib, leftOut, list, live, mib, removed, tied, updateFor } from "../model";
import { link } from "../route";
import { useConsole } from "../state";
import { AppIcon, Button, Chips, Controls, HealthWord, OpenOrStart } from "../ui";

export const kind = (v: VM) => v.app + " · " + (v.policy?.version ?? "by hand") + " · VM " + String(v.id).padStart(2, "0");

export function Apps() {
  const { data, blocked, show } = useConsole();
  const [filter, setFilter] = useState<"All" | "Running" | "Stopped">("All");
  const [icons, setIcons] = useState(localStorage.apps === "icons");
  const apps = installed(data);
  const rows = apps.filter((v) => filter === "All" || live(v) === (filter === "Running"));
  const updates = apps.filter((v) => updateFor(data, v));
  const gone = removed(data);
  const failed = data.task?.phase === "failed" && !data.working;
  const down = apps.filter((v) => v.state === "failed");
  const backupFailed = data.backup?.phase === "failed";
  const left = leftOut(data);
  return (
    <>
      <section className="title">
        <div>
          <h1>Apps</h1>
          <p>
            {apps.filter(live).length} of {apps.length} running, {data.vms.length} of {SLOTS} slots used
          </p>
        </div>
        <div className="actions">
          <Chips label="Filter apps" options={["All", "Running", "Stopped"]} value={filter} pick={setFilter} />
          <Button
            className="wide-only"
            onClick={() => {
              localStorage.apps = icons ? "table" : "icons";
              setIcons(!icons);
            }}
          >
            {icons ? "Show as table" : "Show as icons"}
          </Button>
          <Button disabled={blocked || data.vms.length >= SLOTS} onClick={() => show(<BlankDialog />)}>
            Add blank microVM
          </Button>
        </div>
      </section>
      {(down.length > 0 || backupFailed || left.length > 0 || failed) && (
        <section className="needs-you">
          <h2>Needs you</h2>
          {down.map((v) => (
            <div key={v.id}>
              <span>
                {v.name} {v.result === "oom-kill" ? "ran out of memory" : "stopped working"} and Trine has given up restarting it.
              </span>
              <a className="btn link" href={link("apps", v.id)}>
                Look at it
              </a>
            </div>
          ))}
          {(backupFailed || left.length > 0) && (
            <div>
              <span>{backupFailed ? "The last backup failed." : "The last backup left out " + list(left) + "."}</span>
              <a className="btn link" href={link("backups")}>
                Open backups
              </a>
            </div>
          )}
          {failed && (
            <div>
              <span>The last change didn’t go through. {data.task!.message}</span>
              <a className="btn link" href={link("activity")}>
                Open activity
              </a>
            </div>
          )}
        </section>
      )}
      {!rows.length && <p className="mute">No apps match this filter.</p>}
      {rows.length > 0 && (
        <>
          <div className={"table-box apps-table" + (icons ? " hidden" : "")}>
            <table>
              <thead>
                <tr>
                  <th scope="col">App</th>
                  <th scope="col">Health</th>
                  <th scope="col">Memory</th>
                  <th scope="col">Assigned</th>
                  <th scope="col">PID</th>
                  <th scope="col">Controls</th>
                </tr>
              </thead>
              <tbody>
                {rows.map((v) => (
                  <tr key={v.id}>
                    <th scope="row">
                      <a className="identity" href={link("apps", v.id)}>
                        <AppIcon app={v.app} id={v.id} size={42} />
                        <span>
                          <strong>{v.name}</strong>
                          <small>{kind(v)}</small>
                        </span>
                      </a>
                    </th>
                    <td>
                      <HealthWord vm={v} />
                    </td>
                    <td>{kib(live(v) ? v.pss : null)}</td>
                    <td>{mib(v.assigned)}</td>
                    <td>{v.pid || "–"}</td>
                    <td>
                      <div className="controls">
                        <OpenOrStart vm={v} />
                        <Controls vm={v} />
                      </div>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
          <div className={"app-grid" + (icons ? " chosen" : "")}>
            {rows.map((v) => (
              <a key={v.id} href={link("apps", v.id)} className={live(v) ? "" : "dim"}>
                <AppIcon app={v.app} id={v.id} size={84} />
                <strong>{v.name}</strong>
                <HealthWord vm={v} />
              </a>
            ))}
          </div>
        </>
      )}
      <div className="two">
        <section>
          <h2>{updates.length === 0 ? "Up to date" : updates.length === 1 ? "One update" : updates.length + " updates"}</h2>
          <div>
            {updates.map((v) => {
              const to = updateFor(data, v)!;
              return (
                <div key={v.id} className="line">
                  <AppIcon app={v.app} id={v.id} size={48} />
                  <span>
                    <strong>{v.name}</strong>
                    <small>{change(v.policy!, to)}</small>
                  </span>
                  <Button aria-label={"Update " + v.name} disabled={blocked || !v.healthy || tied(data, v)} onClick={() => show(<VersionDialog vm={v} to={to} />)}>
                    Update
                  </Button>
                </div>
              );
            })}
          </div>
          <p className="mute">{updates.length ? "An app must be running to update. If the new version doesn’t start, Trine puts the old one back." : "New pinned releases show up here."}</p>
        </section>
        <section>
          <h2>Removed, disk kept</h2>
          <div>
            {gone.map((v) => (
              <div key={v.id} className="line">
                <AppIcon app={v.app} id={v.id} size={48} />
                <span>
                  <strong>{v.name}</strong>
                  <small>{kind(v)}</small>
                </span>
                <Button aria-label={"Reattach " + v.name} disabled={blocked} onClick={() => show(<ReattachDialog vm={v} />)}>
                  Reattach
                </Button>
              </div>
            ))}
          </div>
          {!gone.length && <p className="mute">Nothing here. Sites you remove keep their disk and slot, so you can bring them back.</p>}
        </section>
      </div>
    </>
  );
}
