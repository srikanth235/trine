import { useState } from "react";
import type { BackupState, SharedFolder } from "../api";
import { glyphs } from "../art";
import { Secret } from "../secret";
import { useAsk, useTrine } from "../state";
import { AppIcon, Button, Field, Glyph, Input, Problem, Question, Says, appLink } from "../ui";
import { aboutFolder, capital, folderName, size, titleOf, when } from "../words";
import { Erase, Progress } from "./AppPage";

/** Stays at the top until the owner says that they kept the password. */
export function KeepPassword() {
  const { status, show, change } = useTrine();
  if (!status.backup || status.backup.password_saved) return null;
  return (
    <section className="needs-you" aria-labelledby="keep-password">
      <h2 id="keep-password">Keep your backup password</h2>
      <p>
        Your backups are locked with it. Write it down, or put it in a password manager that isn’t on this server. Without it, a new server can’t bring your
        apps back, and nobody can get it back for you.
      </p>
      <Password />
      <div className="actions">
        <Button
          kind="primary"
          onClick={() =>
            show(
              <Question
                title="Did you keep it somewhere else?"
                body="If this server is lost and you don’t have the password, the backup is of no use."
                word="Yes, I have it"
                run={() => change({ do: "kept_backup_password" })}
              />,
            )
          }
        >
          I’ve kept it elsewhere
        </Button>
      </div>
    </section>
  );
}

const Password = () => <Secret name="Backup password" what="the backup password" by={{ do: "show_backup_password" }} />;

/** For the page of the server, where it takes one line. */
export function LastBackup() {
  const { status } = useTrine();
  const wrong = !status.backup || trouble(status.backup);
  return (
    <div className="between">
      <p className={"backup " + (wrong ? "warn" : "mute")}>
        <Glyph d={wrong ? glyphs.alert : glyphs.backups} />
        <span>{status.backup ? last(status.backup) : NONE}</span>
      </p>
      <a className="btn outline" href="/backups">
        {status.backup ? "See backups" : "Set up backups"}
      </a>
    </div>
  );
}
const NONE = "Nothing is backed up. If this server’s disk breaks, what is in your apps is gone.";
const trouble = (backup: BackupState) => backup.failed !== null || Object.keys(backup.skipped).length > 0;
function last({ failed, last_good, skipped }: BackupState) {
  const good = last_good ? "Last backup " + when(last_good) + "." : "No backup yet.";
  if (failed !== null) return good + " The newest one didn’t work.";
  return good + (Object.keys(skipped).length ? " It isn’t complete." : "");
}

export function Backups() {
  const { status, show, change, lost, setNotice } = useTrine();
  const { backup } = status;
  const apps = status.apps.filter((a) => a.health !== "removed");
  // The first one can take hours.
  const running = useAsk("changes", { limit: 20 }).data?.changes.find((c) => c.state === "running" && ["backup", "backup_to"].includes(c.action.do));
  const wait = lost !== null || !!running;
  return (
    <>
      <section className="title">
        <div>
          <h1>Backups</h1>
          <p>A copy of every app goes to another place each night, encrypted. If this server is lost, a new one brings everything back from there.</p>
        </div>
      </section>
      <KeepPassword />
      {running && <Progress id={running.id} />}
      <section className="narrow">
        <h2>Where they go</h2>
        {backup ? (
          <div className="line">
            <span>
              <strong>
                <Says>{capital(backup.called)}</Says>
              </strong>
              <small>
                {last(backup)}{" "}
                {backup.next !== null && !running && (backup.next * 1000 > Date.now() ? "The next one is " + when(backup.next) + "." : "One is due now.")}
              </small>
              {backup.failed !== null && (
                <small className="warn">
                  <Says>{backup.failed}</Says>
                </small>
              )}
            </span>
          </div>
        ) : (
          <p className="backup warn">
            <Glyph d={glyphs.alert} />
            <span>{NONE} A USB drive that stays plugged into the server is enough.</span>
          </p>
        )}
        <div className="actions">
          {backup && (
            <Button kind="outline" disabled={wait} onClick={() => void change({ do: "backup" }).catch((e: Error) => setNotice({ text: e.message }))}>
              Back up now
            </Button>
          )}
          <Button kind={backup ? undefined : "primary"} disabled={wait} onClick={() => show(<Where />)}>
            {backup ? "Change the place" : "Set up backups"}
          </Button>
        </div>
      </section>
      {backup && apps.length > 0 && (
        <section className="narrow">
          <h2>What is in them</h2>
          <div>
            {apps.map(({ name, title }) => (
              <div className="line" key={name}>
                <a className="identity" href={appLink(name, "copies")}>
                  <AppIcon name={name} size={44} />
                  <span>
                    <strong>{title}</strong>
                    <Copied name={name} backup={backup} />
                  </span>
                </a>
              </div>
            ))}
          </div>
          <p className="mute">Open an app to put back an older copy of it.</p>
        </section>
      )}
      <Folders wait={wait} />
      {backup?.password_saved && (
        <section className="narrow">
          <h2>If this server is lost</h2>
          <p className="mute">
            Set up Trine on another computer, and tell your chat there to bring everything back from <Says>{backup.called}</Says>. Trine then asks you for this
            password.
          </p>
          <Password />
        </section>
      )}
    </>
  );
}
const Copied = ({ name, backup: { copied, skipped } }: { name: string; backup: BackupState }) => (
  <>
    <small>{copied[name] ? "Copied " + when(copied[name]) : "Not in the backup yet"}</small>
    {skipped[name] && (
      <small className="warn">
        Left out the last time. <Says>{skipped[name]}</Says>
      </small>
    )}
  </>
);

/** They have no page of their own: what apps do with them is in the apps’ files. */
function Folders({ wait }: { wait: boolean }) {
  const { status, show } = useTrine();
  const { folders = [], backup } = status;
  if (!folders.length) return null;
  return (
    <section className="narrow">
      <h2>Shared folders</h2>
      <div>
        {folders.map((folder) => {
          const { name, copies, left_out } = folder;
          const called = folderName(name);
          return (
            <div className="line" key={name}>
              <span className="identity">
                <AppIcon name={name} size={44} />
                <span>
                  <strong>{called}</strong>
                  <small>{aboutFolder(folder, status)}</small>
                  {left_out ? <small>An app’s file keeps it out of the backup</small> : backup && <Copied name={name} backup={backup} />}
                </span>
              </span>
              <div className="controls">
                {copies.length > 0 && (
                  <Button disabled={wait} aria-label={"Bring back files of " + called} onClick={() => show(<BringBack folder={folder} />)}>
                    Bring back files
                  </Button>
                )}
                {!Object.keys(folder.apps).length && (
                  <Button
                    kind="danger"
                    className="outline"
                    disabled={wait}
                    aria-label={"Erase " + called}
                    onClick={() => show(<Erase name={name} called={titleOf(name, status)} backedUp={copies.length > 0} />)}
                  >
                    Erase
                  </Button>
                )}
              </div>
            </div>
          );
        })}
      </div>
    </section>
  );
}
function BringBack({ folder: { name, copies } }: { folder: SharedFolder }) {
  const { status, change } = useTrine();
  const [copy, pick] = useState(copies[0].id);
  const [part, setPart] = useState("");
  const inside = part.trim().replace(/^\/+|\/+$/g, "");
  return (
    <Question
      title={"Bring back what " + titleOf(name, status) + " had?"}
      icon={<AppIcon name={name} size={48} />}
      body="Only files that are missing now come back. What is in there stays as it is."
      word="Bring back"
      run={() => change({ do: "restore", app: name, copy: inside ? copy + "/" + inside : copy })}
    >
      <fieldset>
        <legend>As it was</legend>
        {copies.map(({ id, at }) => (
          <label key={id} className="tick">
            <input type="radio" name="copy" checked={copy === id} onChange={() => pick(id)} />
            {capital(when(at))}
          </label>
        ))}
      </fieldset>
      <Field label="Only one file or folder in it" hint="Such as Holidays/2024. Leave it empty for everything.">
        <Input maxLength={1000} value={part} onChange={(e) => setPart(e.target.value)} />
      </Field>
    </Question>
  );
}
const OTHER = "other";
/** A drive that is plugged in, or any other place. What opens that is typed on the page of the change. */
function Where() {
  const { status, change } = useTrine();
  const { data, error } = useAsk("drives", {}, 3000);
  const [picked, pick] = useState("");
  const [other, setOther] = useState("");
  const now = status.backup?.to;
  const drives = data?.drives ?? [];
  const to = (picked === OTHER ? other : picked).trim();
  return (
    <Question
      title="Where should backups go?"
      body="Every app is copied there each night, encrypted. The first time is right away."
      word="Go on"
      ready={to !== "" && to !== now}
      run={() => change({ do: "backup_to", to })}
    >
      <fieldset>
        <legend className="sr">Places</legend>
        {drives.map((drive) => (
          <label key={drive.id + drive.name} className="tick">
            <input type="radio" name="to" disabled={!drive.backup_to} checked={picked === drive.backup_to} onChange={() => pick(drive.backup_to!)} />
            <span>
              {drive.name}
              <small>
                {size(drive.size_mib)}
                {drive.free_mib !== null && ", " + size(drive.free_mib) + " free"}
                {drive.backup_to && drive.backup_to === now && ". Backups go there now"}
                {drive.same_disk && ". This server runs from it, so both would be lost together"}
                {drive.problem && (
                  <>
                    . <Says>{drive.problem}</Says>
                  </>
                )}
              </small>
            </span>
          </label>
        ))}
        {data && !drives.some((drive) => drive.backup_to) && <p className="mute">Plug a drive into the server, and it shows up here.</p>}
        <label className="tick">
          <input type="radio" name="to" checked={picked === OTHER} onChange={() => pick(OTHER)} />
          <span>
            Somewhere else
            <small>Storage at another company, another computer, or a folder on another disk.</small>
          </span>
        </label>
      </fieldset>
      {picked === OTHER && (
        <Field
          label="Its address"
          hint="Such as s3:https://s3.example.org/bucket or b2:bucket:folder. Trine asks for its keys next. Your agent can help you find one."
        >
          <Input required autoFocus maxLength={500} value={other} onChange={(e) => setOther(e.target.value)} />
        </Field>
      )}
      <Problem>{error?.message ?? ""}</Problem>
    </Question>
  );
}
