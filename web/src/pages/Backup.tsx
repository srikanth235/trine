import { useState } from "react";
import { ask, type Status } from "../api";
import { glyphs } from "../art";
import { link } from "../route";
import { refresh, useTrine } from "../state";
import { Button, CopyButton, Glyph, Question, Says } from "../ui";
import { list, when } from "../words";

type State = NonNullable<Status["backup"]>;

/** Stays at the top until the owner says that they kept the password. */
export function KeepPassword() {
  const { status, show } = useTrine();
  if (!status.backup || status.backup.password_saved) return null;
  return (
    <section className="needs-you" aria-labelledby="keep-password">
      <h2 id="keep-password">Keep your backup password</h2>
      <p>
        Your backups are locked with it. Write it down, or put it in a password manager that isn’t on this server. Without it, a new server can’t bring your apps
        back, and nobody can get it back for you.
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
                run={async () => {
                  await ask("saved_backup_password", {});
                  refresh();
                }}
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

function Password() {
  const [value, setValue] = useState<string | null>(null);
  const [error, setError] = useState("");
  const reveal = async () => (await ask("backup_password", {})).value;
  return (
    <div className="line secret">
      <span>
        <strong>Backup password</strong>
        {value !== null && <code className="shown">{value}</code>}
        {error && (
          <small className="warn">
            <Says>{error}</Says>
          </small>
        )}
      </span>
      <Button
        aria-label={(value === null ? "Reveal" : "Hide") + " the backup password"}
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
      <CopyButton text={reveal} label="Copy the backup password" />
    </div>
  );
}

export function Backup() {
  const { status } = useTrine();
  if (!status.backup)
    return (
      <p className="mute">
        Nothing is backed up elsewhere. Copies of your apps are kept on this server only, so they don’t help if its disk breaks. To set up a backup, add{" "}
        <code>[backup]</code> with <code>to</code> to <code>/etc/trine/config.toml</code> on the server.
      </p>
    );
  return <Card backup={status.backup} />;
}
function Card({ backup }: { backup: State }) {
  const { status, change, lost, setNotice } = useTrine();
  const skipped = Object.entries(backup.skipped).map(([name, why]) => (status.apps.find((a) => a.name === name)?.title ?? name) + ": " + why);
  const wrong = backup.failed !== null || skipped.length > 0;
  return (
    <div className="stack tight">
      <div className="between">
        <p className={"backup " + (wrong ? "warn" : "mute")}>
          <Glyph d={wrong ? glyphs.alert : glyphs.clock} />
          <span>
            {backup.last_good ? "Last backup " + when(backup.last_good) + "." : "No backup yet."}{" "}
            {backup.next !== null && (backup.next * 1000 > Date.now() ? "The next one is " + when(backup.next) + "." : "One is due now.")} It goes to{" "}
            <code>{backup.to}</code>.{backup.failed !== null && " The last one didn’t work: " + backup.failed}
            {skipped.length > 0 && " Left out: " + list(skipped)}
          </span>
        </p>
        <Button kind="outline" disabled={lost !== null} onClick={() => void change({ do: "backup" }).catch((e: Error) => setNotice({ text: e.message }))}>
          Back up now
        </Button>
      </div>
      {backup.password_saved && <Password />}
      <p>
        <a href={link("activity")}>Each backup is in Activity</a>
      </p>
    </div>
  );
}
