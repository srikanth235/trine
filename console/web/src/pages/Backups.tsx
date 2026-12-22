import type { VM } from "../api";
import { BackupDialog, RestoreDialog } from "../dialogs";
import { installed, leftOut, list, mib, tied, when } from "../model";
import { link } from "../route";
import { backupStep } from "../shell";
import { useConsole } from "../state";
import { AppIcon, Button } from "../ui";

export const atBoot = (v: VM) => (!v.policy ? "By hand" : v.paused ? "Paused" : v.policy.autostart ? "Starts" : "By hand");
export const afterCrash = (v: VM) =>
  (v.policy?.restart ? "Restarts" : "Stays down") + (v.restarts ? ", " + v.restarts + " so far" : "");

export function Backups() {
  const { data, blocked, show } = useConsole();
  const { backup: b, schedule } = data;
  const apps = installed(data);
  const saving = data.vms.find((v) => v.id === b?.slot);
  const included = apps.filter((v) => v.policy?.backup);
  const copies = data.snapshots ?? [];
  const failed = b?.phase === "failed";
  const left = leftOut(data);
  const line =
    b?.phase === "running"
      ? backupStep(b, saving?.name)
      : failed
        ? "The last run failed" + (saving ? " while copying " + saving.name : "") + ". Check trine-backup.service in the Pi’s journal."
        : left.length
          ? "The last copy finished " + when(b!.last! * 1000) + " without " + list(left) + ". Trine keeps every older copy until all apps are copied again. Check trine-backup.service in the Pi’s journal."
          : b?.last
          ? "Verified. The last copy finished " + when(b.last * 1000) + "."
          : "No copies yet. The first one runs at " + schedule.daily + ".";
  return (
    <>
      <section className="title">
        <div>
          <h1>Backups</h1>
          <p role="status" className={failed || left.length ? "warn" : ""}>
            {line}
          </p>
        </div>
        <Button kind="primary" disabled={blocked || !included.length} onClick={() => show(<BackupDialog />)}>
          Back up now
        </Button>
      </section>
      <section className="stats" aria-label="Schedule">
        <Stat label="Every night" value={schedule.daily + " IST"} note={"Keeps the latest " + schedule.keep} />
        <Stat label="Last good copy" value={b?.last ? when(b.last * 1000) : "None yet"} note={b?.last && b.bytes != null ? (b.bytes / 1048576).toFixed(1) + " MiB added" : ""} />
        <Stat label="Kept on the Pi" value={String(b?.sets ?? copies.length)} note={included.length + " apps and the controller"} />
        <Stat label="Free space floor" value={mib(schedule.reserve_mib)} note="Stays free after a backup" />
      </section>
      <section>
        <h2>Recovery points</h2>
        {!copies.length && <p className="mute">Copies show up here after the first backup.</p>}
        {copies.length > 0 && (
          <div className="table-box">
            <table className="points">
              <thead>
                <tr>
                  <th scope="col">Taken</th>
                  <th scope="col">Snapshot</th>
                  <th scope="col">Restore one app</th>
                  <th scope="col">Controller</th>
                </tr>
              </thead>
              <tbody>
                {copies.map((s) => (
                  <tr key={s.id}>
                    <th scope="row">{when(Date.parse(s.time))}</th>
                    <td>
                      <code>{s.id.slice(0, 12)}</code>
                    </td>
                    <td>
                      <div className="controls">
                        {apps
                          .filter((v) => v.policy && s.apps.includes(v.id))
                          .map((v) => (
                            <button key={v.id} type="button" className="restore" title={v.name} aria-label={"Restore " + v.name + " from " + when(Date.parse(s.time))} disabled={blocked || tied(data, v)} onClick={() => show(<RestoreDialog vm={v} copy={s.id} />)}>
                              <AppIcon app={v.app} id={v.id} size={30} />
                            </button>
                          ))}
                      </div>
                    </td>
                    <td>{s.controller ? "Included" : "Missing"}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
        <p className="mute">
          Pick an app to restore it. {data.network?.enabled && "Git and Local mail are faded because the mail connection ties them together. Revoke it in Access first. "}
          Snapshots are on this Pi, encrypted with Restic. Your Mac holds a copy of the repository password.
        </p>
      </section>
      <section>
        <h2>App policies</h2>
        <div className="table-box">
          <table className="policies">
            <thead>
              <tr>
                <th scope="col">App</th>
                <th scope="col">At boot</th>
                <th scope="col">If it crashes</th>
                <th scope="col">Cap</th>
                <th scope="col">Disk</th>
                <th scope="col">Nightly copy</th>
                <th scope="col">
                  <span className="sr">Edit</span>
                </th>
              </tr>
            </thead>
            <tbody>
              {apps.map((v) => (
                <tr key={v.id}>
                  <th scope="row">
                    <a className="identity" href={link("apps", v.id)}>
                      <AppIcon app={v.app} id={v.id} size={36} />
                      <strong>{v.name}</strong>
                    </a>
                  </th>
                  {v.policy ? (
                    <>
                      <td>{atBoot(v)}</td>
                      <td>{afterCrash(v)}</td>
                      <td>{mib(v.policy.limit_mib)}</td>
                      <td>{mib(v.policy.disk_mib)}</td>
                      <td>{v.policy.backup ? "Yes" : "No"}</td>
                      <td>
                        <a className="btn link" href={link("apps", v.id, "settings")} aria-label={"Edit the settings for " + v.name}>
                          Edit
                        </a>
                      </td>
                    </>
                  ) : (
                    <td colSpan={6} className="mute">
                      Added by hand, outside Trine’s policies and nightly copies
                    </td>
                  )}
                </tr>
              ))}
            </tbody>
          </table>
        </div>
        <p className="mute">Automatic recovery allows four starts in three minutes. An app you stop stays stopped across boots until you start it.</p>
      </section>
    </>
  );
}
const Stat = ({ label, value, note }: { label: string; value: string; note: string }) => (
  <div>
    <small>{label}</small>
    <b>{value}</b>
    <small>{note}</small>
  </div>
);
