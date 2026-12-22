import { LinkDialog, SecretDialog } from "../dialogs";
import { configurable, installed, when } from "../model";
import { useConsole, useSettings } from "../state";
import { AppIcon, Button, Facts, Problem } from "../ui";

const results: Record<string, string> = { authenticated: "Signs in", denied: "Blocked" };
const result = (s = "untested") => results[s] ?? s[0].toUpperCase() + s.slice(1);

export function Access() {
  const { data, blocked, show } = useConsole();
  const { saved, current, error, retry } = useSettings();
  const wait = blocked || !current;
  const net = data.network;
  const on = !!net?.enabled;
  const ends = data.vms.filter((v) => v.id === 3 || v.id === 4);
  const ready = ends.length === 2 && ends.every((v) => v.policy?.packaged && v.healthy);
  const off = blocked || !ready;
  const apps = installed(data).filter(configurable);
  return (
    <>
      <section className="title">
        <div>
          <h1>Access</h1>
        </div>
      </section>
      <section>
        <h2>Private connections</h2>
        <p className="mute">Apps can’t see each other. This is the one route you can open.</p>
        <div className={"route" + (on ? " open" : "")}>
          <span>
            <AppIcon app="Forgejo" size={60} />
            <strong>{ends.find((v) => v.id === 3)?.name ?? "Git"}</strong>
          </span>
          <span className="wire">
            <strong>{on ? "Git can send mail" : "Closed"}</strong>
            <i aria-hidden />
            <small>SMTP, port 587, STARTTLS, one way</small>
          </span>
          <span>
            <AppIcon app="Stalwart" size={60} />
            <strong>{ends.find((v) => v.id === 4)?.name ?? "Local mail"}</strong>
          </span>
        </div>
        <div className="two">
          <section>
            <Facts
              rows={[
                ["Address", "mail.trine.home.arpa"],
                ["Credential", on ? "forgejo@trine.home.arpa, generation " + net!.generation : "None"],
                ["Git to mail", result(net?.forward)],
                ["Mail to Git", result(net?.reverse)],
                ["Checked", net?.tested ? when(net.tested * 1000) : "Never"],
              ]}
            />
          </section>
          <section>
            <p className="mute">{ready ? "Only Git can ask for the credential, and it never reaches the browser. Both apps restart when you allow, rotate or revoke it." : "Start Git and Local mail on their current releases to manage this."}</p>
            <div className="actions">
              <Button disabled={off} onClick={() => show(<LinkDialog kind="probe" />)}>
                Test connection
              </Button>
              {on && (
                <Button disabled={off} onClick={() => show(<LinkDialog kind="rotate" />)}>
                  Rotate credential
                </Button>
              )}
              <Button kind={on ? "danger" : "primary"} disabled={off} onClick={() => show(<LinkDialog kind={on ? "disconnect" : "connect"} />)}>
                {on ? "Revoke access" : "Allow mail"}
              </Button>
            </div>
          </section>
        </div>
      </section>
      <section>
        <div className="title small-title">
          <h2>Shared secrets</h2>
          <Button kind="primary" disabled={wait} onClick={() => show(<SecretDialog op="create" revision={saved!.revision} />)}>
            New secret
          </Button>
        </div>
        <p className="mute">Store a value once, then grant it to the apps that need it. Encrypted on the Pi and in backups.</p>
        {error && (
          <div className="line">
            <Problem>{error}</Problem>
            <Button onClick={retry}>Try again</Button>
          </div>
        )}
        {!saved && !error && <p role="status">Loading secrets…</p>}
        {saved && !saved.secrets.length && <p>No shared secrets yet. New ones start with no app access.</p>}
        {saved && (
          <div className="cards">
            {saved.secrets.map((s) => {
              const granted = data.vms.filter((v) => s.grants[v.id]);
              return (
                <article key={s.name} className="card">
                  <header>
                    <strong>{s.name}</strong>
                    <small>
                      {granted.length} of {apps.length} apps
                    </small>
                  </header>
                  {granted.map((v) => (
                    <div key={v.id} className="line">
                      <AppIcon app={v.app} id={v.id} size={36} />
                      <span>
                        {v.name}
                        <code>{s.grants[v.id]}</code>
                      </span>
                      <Button kind="link" className="bad" disabled={wait} aria-label={"Revoke " + s.name + " from " + v.name} onClick={() => show(<SecretDialog op="revoke" secret={s} vm={v} revision={saved.revision} />)}>
                        Revoke
                      </Button>
                    </div>
                  ))}
                  <div className="actions">
                    <Button disabled={wait || apps.every((v) => s.grants[v.id])} aria-label={"Grant " + s.name} onClick={() => show(<SecretDialog op="grant" secret={s} revision={saved.revision} />)}>
                      Grant access
                    </Button>
                    <Button disabled={wait} aria-label={"Rotate " + s.name} onClick={() => show(<SecretDialog op="rotate" secret={s} revision={saved.revision} />)}>
                      Rotate
                    </Button>
                    {!granted.length && (
                      <Button kind="danger" disabled={wait} aria-label={"Delete " + s.name} onClick={() => show(<SecretDialog op="delete" secret={s} revision={saved.revision} />)}>
                        Delete
                      </Button>
                    )}
                  </div>
                </article>
              );
            })}
          </div>
        )}
      </section>
    </>
  );
}
