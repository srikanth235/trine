import { useEffect, useState, type ReactNode } from "react";
import { Popover } from "@base-ui/react/popover";
import { glyphs } from "./art";
import { leftOut, clock, health, installed, updateFor } from "./model";
import { link, pages, useRoute, type Page } from "./route";
import { useConsole, type Gate } from "./state";
import { AppIcon, Button, Field, Glyph, Input, Mark, Problem } from "./ui";
import { allLooks } from "./art";

const names: Record<Page, string> = { store: "Store", apps: "Apps", backups: "Backups", access: "Access", box: "Box", activity: "Activity" };
const useMedia = (query: string) => {
  const [on, setOn] = useState(() => matchMedia(query).matches);
  useEffect(() => {
    const m = matchMedia(query);
    const change = () => setOn(m.matches);
    m.addEventListener("change", change);
    return () => m.removeEventListener("change", change);
  }, [query]);
  return on;
};
const storedTheme = localStorage.theme as string | undefined;
document.documentElement.dataset.theme =
  storedTheme ?? (matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light");

function ConnectionMenu({ phone }: { phone?: boolean }) {
  const { stale, work, seen, signOut, data } = useConsole();
  const [theme, setTheme] = useState(document.documentElement.dataset.theme!);
  const word = stale ? "Stale" : work || data.backup?.phase === "running" ? "Updating" : "Live";
  const flip = () => {
    const next = theme === "dark" ? "light" : "dark";
    document.documentElement.dataset.theme = localStorage.theme = next;
    setTheme(next);
  };
  return (
    <Popover.Root>
      <Popover.Trigger className={phone ? "connection pill" : "connection nav-item"} aria-label={"Whitefield, " + word}>
        <i className={stale ? "warn" : "ok"} aria-hidden />
        <span>
          Whitefield <small>{word}</small>
        </span>
      </Popover.Trigger>
      <Popover.Portal>
        <Popover.Positioner className="over" side={phone ? "bottom" : "top"} align={phone ? "end" : "start"} sideOffset={8}>
          <Popover.Popup className="menu" aria-label="Connection">
            <p>
              Private SSH connection to raspberrypi4.local
              <br />
              Updated {new Date(seen).toLocaleTimeString("en-GB")}
            </p>
            <Button onClick={flip}>{theme === "dark" ? "Light theme" : "Dark theme"}</Button>
            <Button onClick={signOut}>Sign out</Button>
          </Popover.Popup>
        </Popover.Positioner>
      </Popover.Portal>
    </Popover.Root>
  );
}

export function Shell({ children }: { children: ReactNode }) {
  const { data, work, stale, seen, notice, toast, warn, dialog, refresh } = useConsole();
  const route = useRoute();
  const phone = useMedia("(max-width: 859px)");
  const narrow = useMedia("(max-width: 1179px)");
  const [choice, setChoice] = useState<boolean | null>(null);
  const slim = choice ?? narrow;
  const apps = installed(data);
  const updates = apps.filter((v) => updateFor(data, v)).length;
  const trouble = apps.some((v) => v.state === "failed");
  const running = data.backup?.phase === "running";
  const saving = data.vms.find((v) => v.id === data.backup?.slot);
  useEffect(() => {
    scrollTo(0, 0);
    const app = route.page === "apps" && data.vms.find((v) => String(v.id) === route.id);
    document.title = (app ? app.name : names[route.page]) + " · Trine";
  }, [route.page, route.id]);

  const badge = (p: Page) => {
    if (p === "apps" && trouble) return <em className="alert" title="An app is down">!</em>;
    if (p === "apps" && updates) return <em title={updates + " updates"}>{updates}</em>;
    if (p === "backups" && data.backup?.phase === "failed") return <em className="alert" title="The last backup failed">!</em>;
    if (p === "backups" && leftOut(data).length) return <em className="alert" title="The last backup left out an app">!</em>;
    return null;
  };
  const item = (p: Page) => (
    <a key={p} className="nav-item" href={link(p)} title={slim && !phone ? names[p] : undefined} aria-current={route.page === p && !(route.page === "apps" && route.id && !phone) ? "page" : undefined}>
      <Glyph d={glyphs[p]} />
      <span>{names[p]}</span>
      {badge(p)}
    </a>
  );
  return (
    <div className={"shell" + (phone ? " phone" : slim ? " slim" : "")}>
      {phone ? (
        <header className="topbar">
          <a href={link("apps")} aria-label="Trine, go to your apps">
            <Mark />
          </a>
          <ConnectionMenu phone />
        </header>
      ) : (
        <aside>
          <a className="home" href={link("apps")} aria-label="Trine, go to your apps">
            <Mark />
          </a>
          <nav aria-label="Main">{pages.map(item)}</nav>
          <nav aria-label="Installed apps" className="installed">
            <span className="caption">Installed</span>
            {apps.map((v) => {
              const h = work?.id === v.id ? { word: "Working", tone: "off" } : health(v);
              const here = route.page === "apps" && route.id === String(v.id);
              return (
                <a key={v.id} className={"nav-item app " + h.tone} href={link("apps", v.id, here || (route.page === "apps" && route.id) ? route.tab : "")} aria-current={here ? "page" : undefined} title={v.name + ", " + h.word}>
                  <span className="thumb">
                    <AppIcon app={v.app} id={v.id} size={24} />
                    <i aria-hidden />
                  </span>
                  <span>{v.name}</span>
                  {h.tone === "ok" ? <i className="dot" aria-label="Healthy" /> : <small>{v.state === "failed" ? "Down" : h.word}</small>}
                </a>
              );
            })}
          </nav>
          <div className="foot">
            <ConnectionMenu />
            <Button kind="icon" aria-label={slim ? "Expand sidebar" : "Collapse sidebar"} title={slim ? "Expand sidebar" : "Collapse sidebar"} onClick={() => setChoice(!slim)}>
              <Glyph d={"M5 3.5h10a1.5 1.5 0 0 1 1.5 1.5v10a1.5 1.5 0 0 1-1.5 1.5H5A1.5 1.5 0 0 1 3.5 15V5A1.5 1.5 0 0 1 5 3.5z" + (slim ? "M14 3.5v13M8.5 7.5L11 10l-2.5 2.5" : "M7.5 3.5v13M14 7.5L11.5 10l2.5 2.5")} />
            </Button>
          </div>
        </aside>
      )}
      <div className="body">
        <div className="banners">
        {stale && (
          <div className="banner warn" role="alert">
            <span>
              <strong>Readings paused.</strong> Last update {clock(seen)}. Check your SSH tunnel, or open Trine.command again.
            </span>
            <Button onClick={() => void refresh()}>Reconnect</Button>
          </div>
        )}
        {work && !stale && (
          <div className="banner busy" role="status">
            <span>
              <strong>{work.label}.</strong> Other changes wait until it finishes.
            </span>
          </div>
        )}
        {running && !work && !stale && (
          <div className="banner busy" role="status">
            <span>
              <strong>Backing up.</strong> {backupStep(data.backup!, saving?.name)} Other changes wait until it finishes.
            </span>
          </div>
        )}
        {notice && (
          <div className="banner warn" role="alert">
            <span>{notice}</span>
            <Button kind="icon" aria-label="Dismiss" onClick={() => warn("")}>
              <Glyph d={glyphs.close} />
            </Button>
          </div>
        )}
        </div>
        <main>{children}</main>
      </div>
      {phone && (
        <nav aria-label="Main" className="bottombar">
          {(["store", "apps", "backups", "box"] as Page[]).map(item)}
          <Popover.Root>
            <Popover.Trigger className="nav-item" aria-current={["access", "activity"].includes(route.page) ? "page" : undefined}>
              <Glyph d="M4.5 10h.1M10 10h.1M15.5 10h.1" />
              <span>More</span>
            </Popover.Trigger>
            <Popover.Portal>
              <Popover.Positioner className="over" side="top" align="end" sideOffset={12}>
                <Popover.Popup className="menu" aria-label="More">
                  {(["access", "activity"] as Page[]).map((p) => (
                    <Popover.Close key={p} render={<a className="btn soft" href={link(p)} />} nativeButton={false}>
                      {names[p]}
                    </Popover.Close>
                  ))}
                </Popover.Popup>
              </Popover.Positioner>
            </Popover.Portal>
          </Popover.Root>
        </nav>
      )}
      {toast && (
        <p className="toast" role="status">
          {toast}
        </p>
      )}
      {dialog}
    </div>
  );
}
export const backupStep = (b: { count?: number; total?: number }, saving?: string) =>
  saving ? "Saving " + saving + ", " + (b.count ?? 0) + " of " + (b.total ?? 0) + " done." : b.count ? "Verifying the snapshot." : "Preparing disks.";

export function SignIn({ gate }: { gate: Gate }) {
  const [key, setKey] = useState("");
  const { state } = gate;
  return (
    <main className="sign-in">
      <div className="wall" aria-hidden>
        <div>
          {[...allLooks, ...allLooks].map((l, i) => (
            <svg key={i} className="app-icon" viewBox="0 0 100 100" style={{ backgroundColor: l.tile }}>
              <path d={l.a} fill={l.aFill} fillRule="evenodd" />
              <path d={l.b} fill={l.stroke ? "none" : l.bFill} stroke={l.stroke ? l.bFill : "none"} strokeWidth={l.stroke} />
            </svg>
          ))}
        </div>
      </div>
      <section>
        <Mark />
        <h1>{state === "unreachable" ? "Can’t reach Whitefield" : state === "connecting" ? "Connecting…" : "Sign in to Whitefield"}</h1>
        {state === "unreachable" && (
          <>
            <p>The Pi isn’t answering. Open Trine.command on your Mac to bring the SSH tunnel back.</p>
            <div>
              <Button kind="primary" onClick={gate.retry}>
                Try again
              </Button>
            </div>
          </>
        )}
        {state === "signed-out" && (
          <>
            <p>Open Trine.command on your Mac and this signs in by itself. Or paste the administrator key.</p>
            <form
              onSubmit={(e) => {
                e.preventDefault();
                gate.signIn(key.trim());
              }}
            >
              <Field label="Administrator key">
                <Input autoFocus required type="password" autoComplete="current-password" value={key} onChange={(e) => setKey(e.target.value)} />
              </Field>
              <Problem>{gate.error}</Problem>
              <Button type="submit" kind="primary">
                Sign in
              </Button>
            </form>
          </>
        )}
      </section>
    </main>
  );
}
