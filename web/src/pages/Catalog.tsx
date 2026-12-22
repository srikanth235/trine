import { useState } from "react";
import type { CatalogEntry } from "../api";
import { lookOf } from "../art";
import { link } from "../route";
import { useAsk, useTrine } from "../state";
import { AppIcon, Back, Button, Facts, FileText, Problem, Shapes, Tell, appLink, Says } from "../ui";
import { list, written } from "../words";

function Banner({ name }: { name: string }) {
  const look = lookOf(name);
  return (
    <svg className="art" aria-hidden viewBox="0 0 1180 380" preserveAspectRatio="xMidYMid slice" style={{ backgroundColor: look.tile }}>
      <g transform="rotate(-9 590 190)">
        {Array.from({ length: 28 }, (_, n) => (
          <svg key={n} x={-60 + (n % 7) * 190} y={-170 + Math.floor(n / 7) * 200 + ((n % 7) % 2) * 100} width="150" height="150" viewBox="0 0 100 100">
            {"letter" in look ? (
              <text x="50" y="76" textAnchor="middle" fill="#fff" className="letter-icon">
                {look.letter}
              </text>
            ) : (
              <Shapes look={look} />
            )}
          </svg>
        ))}
      </g>
    </svg>
  );
}
const Get = ({ entry: { installed, manifest: m }, kind = "outline" }: { entry: CatalogEntry; kind?: "outline" | "primary" }) =>
  installed ? (
    <a className="btn soft" href={appLink(m.name)} aria-label={"Installed. Go to " + m.title}>
      Installed
    </a>
  ) : (
    <a className={"btn " + kind} href={link("catalog", m.name)} aria-label={"Get " + m.title}>
      Get
    </a>
  );
export function Catalog() {
  const { data, error } = useAsk("catalog", {}, 15000);
  const top = data?.apps.find((e) => !e.installed && !("letter" in lookOf(e.manifest.name)));
  return (
    <>
      <section className="title">
        <div>
          <h1>What are you hosting next?</h1>
          <p>These are ready to install. Your agent can add anything else that comes as a container.</p>
        </div>
      </section>
      <Tell label="For something that isn’t here, tell your agent">
        Install an app for my recipes on my Trine server. Compare a few and tell me which you’d pick.
      </Tell>
      {error && (
        <p>
          <Says>{error.message}</Says>
        </p>
      )}
      {top && (
        <article className="feature">
          <a href={link("catalog", top.manifest.name)} tabIndex={-1} aria-hidden>
            <Banner name={top.manifest.name} />
          </a>
          <div className="line">
            <AppIcon name={top.manifest.name} size={48} />
            <span>
              <h2>{top.manifest.title}</h2>
              <small>{top.manifest.about}</small>
            </span>
            <Get entry={top} kind="primary" />
          </div>
        </article>
      )}
      {data && !data.apps.length && <p className="mute">The catalog is empty on this server.</p>}
      {!!data?.apps.length && (
        <section>
          <h2>In the catalog</h2>
          <div className="shelf">
            {data.apps.map((e) => (
              <div key={e.manifest.name} className="line">
                <a className="identity" href={link("catalog", e.manifest.name)}>
                  <AppIcon name={e.manifest.name} size={54} />
                  <span>
                    <strong>{e.manifest.title}</strong>
                    <small>{e.manifest.about}</small>
                    <small>Up to {written(e.manifest.memory)} of memory</small>
                  </span>
                </a>
                <Get entry={e} />
              </div>
            ))}
          </div>
        </section>
      )}
    </>
  );
}
export function CatalogApp({ name }: { name: string }) {
  const { data } = useAsk("catalog", {}, 15000);
  const { change } = useTrine();
  const [sending, setSending] = useState(false);
  const [error, setError] = useState("");
  const entry = data?.apps.find((e) => e.manifest.name === name);
  if (!data) return <p className="mute">Loading…</p>;
  if (!entry)
    return (
      <p>
        That app isn’t in <a href="/catalog">the catalog</a>.
      </p>
    );
  const m = entry.manifest;
  const { outbound = [], uses = [] } = m.network;
  const typed = Object.values(m.secrets ?? {}).filter((s) => !s.generate).length;
  return (
    <>
      <Back to="/catalog">Catalog</Back>
      <section className="hero">
        <AppIcon name={name} size={112} />
        <div>
          <h1>{m.title}</h1>
          <p>{m.about}</p>
        </div>
        {entry.installed ? (
          <Get entry={entry} />
        ) : (
          <Button
            kind="primary"
            disabled={sending}
            onClick={async () => {
              setSending(true);
              setError("");
              try {
                await change({ do: "apply", file: entry.file });
              } catch (e) {
                setError((e as Error).message);
              }
              setSending(false);
            }}
          >
            {sending ? "Installing…" : "Install"}
          </Button>
        )}
      </section>
      <Problem>{error}</Problem>
      <Banner name={name} />
      <div className="two">
        <section>
          <h2>{entry.installed ? "It’s on your server" : "Or let your agent do it"}</h2>
          {entry.installed ? (
            <p className="mute">
              <a href={appLink(name)}>Go to {m.title}</a>
            </p>
          ) : (
            <>
              <p className="mute">It can also set it up the way you like, and check that it works.</p>
              <Tell label="Tell your agent">{"Install " + m.title + " on my Trine server, and tell me how to sign in."}</Tell>
            </>
          )}
        </section>
        <section>
          <h2>On your server</h2>
          <Facts
            rows={[
              ["Memory", "Up to " + written(m.memory)],
              ["Disk", "Up to " + written(m.disk)],
              [
                "May reach",
                outbound.length || uses.length
                  ? list([...outbound.map((o) => (o === "https" ? "any website" : o)), ...uses.map((u) => u + " from another app")])
                  : "Nothing outside itself",
              ],
              ...(typed
                ? ([
                    [
                      "Asks you for",
                      list(
                        Object.entries(m.secrets!)
                          .filter(([, s]) => !s.generate)
                          .map(([n]) => n),
                      ),
                    ],
                  ] as [string, string][])
                : []),
              ...(m.website
                ? ([
                    [
                      "Website",
                      <a href={m.website} target="_blank" rel="noopener noreferrer">
                        {m.website.replace("https://", "")}
                      </a>,
                    ],
                  ] as [string, React.ReactNode][])
                : []),
            ]}
          />
        </section>
      </div>
      <details>
        <summary>The app’s file</summary>
        <FileText file={entry.file} label="The app’s file" />
      </details>
    </>
  );
}
