import type { AppName } from "../api";
import { lookOf } from "../art";
import { InstallDialog } from "../dialogs";
import { SLOTS, about, appNames, headroom, installed, mib, packageOf } from "../model";
import { link } from "../route";
import { useConsole } from "../state";
import { AppIcon, Button, Facts, Glyph, OpenOrStart } from "../ui";
import { glyphs } from "../art";

/** Zola can be installed again and again. The other apps have one fixed slot each. */
function Get({ app, kind }: { app: AppName; kind: "primary" | "outline" }) {
  const { data, blocked, show } = useConsole();
  const release = packageOf(data, app);
  if (app === "Zola")
    return (
      <Button kind={kind} aria-label="Get Zola" disabled={blocked || !release || data.vms.length >= SLOTS} onClick={() => show(<InstallDialog release={release!} />)}>
        Get
      </Button>
    );
  const have = installed(data).find((v) => v.app === app);
  return have ? <OpenOrStart vm={have} kind={kind} /> : <span className="mute small">Set up from the Pi</span>;
}
function Banner({ app }: { app: AppName }) {
  const look = lookOf(app);
  return (
    <svg className="art" aria-hidden viewBox="0 0 1180 380" preserveAspectRatio="xMidYMid slice" style={{ backgroundColor: look.tile }}>
      <g transform="rotate(-9 590 190)">
        {Array.from({ length: 28 }, (_, n) => (
          <svg key={n} x={-60 + (n % 7) * 190} y={-170 + Math.floor(n / 7) * 200 + ((n % 7) % 2) * 100} width="150" height="150" viewBox="0 0 100 100">
            <path d={look.a} fill={look.aFill} fillRule="evenodd" />
            <path d={look.b} fill={look.stroke ? "none" : look.bFill} stroke={look.stroke ? look.bFill : "none"} strokeWidth={look.stroke} strokeLinecap="round" strokeLinejoin="round" />
          </svg>
        ))}
      </g>
    </svg>
  );
}
export function Store() {
  const { data } = useConsole();
  const shelf = appNames.filter((a) => packageOf(data, a));
  const free = headroom(data);
  return (
    <>
      <section className="title">
        <div>
          <h1>What are you hosting next?</h1>
          <p>
            {mib(free)} left in the boot budget, {SLOTS - data.vms.length} slots free
          </p>
        </div>
      </section>
      {shelf.includes("Zola") && (
        <article className="feature">
          <a href={link("store", "zola")} aria-label="See Zola">
            <Banner app="Zola" />
          </a>
          <div className="line">
            <AppIcon app="Zola" size={48} />
            <span>
              <h2>A site of your own</h2>
              <small>Zola serves a static site from its own microVM. Add one for every idea.</small>
            </span>
            <Get app="Zola" kind="primary" />
          </div>
        </article>
      )}
      <section>
        <h2>In the store</h2>
        <div className="shelf">
          {shelf.map((app) => {
            const release = packageOf(data, app)!;
            return (
              <div key={app} className="line">
                <a className="identity" href={link("store", about[app].profile)}>
                  <AppIcon app={app} size={54} />
                  <span>
                    <strong>{app}</strong>
                    <small>{about[app].line}</small>
                    <small>{mib(release.limit_mib)} cap</small>
                  </span>
                </a>
                <Get app={app} kind="outline" />
              </div>
            );
          })}
        </div>
      </section>
    </>
  );
}
export function StoreApp({ profile }: { profile: string }) {
  const { data } = useConsole();
  const app = appNames.find((a) => about[a].profile === profile);
  const release = app && packageOf(data, app);
  if (!app || !release) return <p>That app isn’t in the store.</p>;
  const info = about[app];
  const have = installed(data).filter((v) => v.app === app);
  return (
    <>
      <a className="back" href={link("store")}>
        <Glyph d={glyphs.back} size={16} />
        Store
      </a>
      <section className="hero">
        <AppIcon app={app} size={112} />
        <div>
          <h1>{app}</h1>
          <p>{info.line}</p>
        </div>
        <Get app={app} kind="primary" />
      </section>
      <Banner app={app} />
      <div className="two">
        <section>
          <p className="lede">{info.about}</p>
          <p className="mute">Open source, {info.licence}.</p>
          {have.length > 0 && (
            <p className="mute">
              On this box:{" "}
              {have.map((v, i) => (
                <span key={v.id}>
                  {i > 0 && ", "}
                  <a href={link("apps", v.id)}>{v.name}</a>
                </span>
              ))}
            </p>
          )}
        </section>
        <section>
          <h3>On your box</h3>
          <Facts
            rows={[
              ["Release", release.version],
              ["Memory", mib(release.limit_mib) + " cap, " + mib(headroom(data)) + " left in the boot budget"],
              ["Guest", "1 vCPU, " + mib(release.guest_mib) + " of RAM"],
              ["Disk", mib(release.disk_mib) + ", its own"],
              ["Internet", info.internet],
              ["Home network", "None"],
              ["Other apps", app === "Forgejo" ? info.reach : "None"],
              ["Image", "sha256 " + release.image_sha256.slice(0, 14) + "…, read-only root"],
            ]}
          />
        </section>
      </div>
    </>
  );
}
