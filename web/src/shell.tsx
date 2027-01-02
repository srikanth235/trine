import { useEffect, useRef, useState, type ReactNode } from "react";
import { Popover } from "@base-ui/react/popover";
import { glyphs } from "./art";
import { useRoute } from "./route";
import { refresh, useTrine } from "./state";
import { AppIcon, Button, Glyph, Mark, Says, appLink } from "./ui";
import { way } from "./way";
import { healthWord, when } from "./words";

const pages = [
  { path: "/", name: "Home", glyph: glyphs.home },
  { path: "/catalog", name: "Catalog", glyph: glyphs.catalog },
  { path: "/people", name: "People", glyph: glyphs.person },
  { path: "/backups", name: "Backups", glyph: glyphs.backups },
  { path: "/activity", name: "Activity", glyph: glyphs.activity },
  { path: "/agents", name: "Agents", glyph: glyphs.agents },
];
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
// Without a choice the page looks like the rest of the device.
if (localStorage.theme) document.documentElement.dataset.theme = localStorage.theme;

function Menu({ phone }: { phone?: boolean }) {
  const { status, lost, signOut } = useTrine();
  const system = useMedia("(prefers-color-scheme: dark)") ? "dark" : "light";
  const [theme, setTheme] = useState(document.documentElement.dataset.theme ?? system);
  const flip = () => {
    const next = theme === "dark" ? "light" : "dark";
    if (next === system) {
      delete document.documentElement.dataset.theme;
      localStorage.removeItem("theme");
    } else document.documentElement.dataset.theme = localStorage.theme = next;
    setTheme(next);
  };
  return (
    <Popover.Root>
      <Popover.Trigger className={phone ? "connection pill" : "connection nav-item"}>
        <i className={lost !== null ? "warn" : "ok"} aria-hidden />
        <span>
          {status.host} <small>{lost !== null ? "Not reachable" : status.simulated ? "Pretend" : "Live"}</small>
        </span>
      </Popover.Trigger>
      <Popover.Portal>
        {/* Fixed, so that it doesn't keep the page wide when someone turns their phone. */}
        <Popover.Positioner className="over" positionMethod="fixed" side={phone ? "bottom" : "top"} align={phone ? "end" : "start"} sideOffset={8}>
          <Popover.Popup className="menu" aria-label="Server">
            <p>
              Trine {status.version}
              {status.simulated && ". This server is pretend, so nothing here is real."}
            </p>
            <Button onClick={flip}>{theme === "dark" ? "Light theme" : "Dark theme"}</Button>
            {/* A connected device opens with its owner's finger, so there is nothing to sign out of. */}
            {way.leave ? <Button onClick={way.leave}>Forget this server</Button> : <Button onClick={signOut}>Sign out</Button>}
          </Popover.Popup>
        </Popover.Positioner>
      </Popover.Portal>
    </Popover.Root>
  );
}

export function Shell({ children }: { children: ReactNode }) {
  const { status, lost, notice, setNotice, toast, dialog } = useTrine();
  const route = useRoute();
  const phone = useMedia("(max-width: 859px)");
  const path = "/" + route.join("/");
  const main = useRef<HTMLElement>(null);
  const first = useRef(true);
  // A tab keeps its app's place. Another page starts at the top, and a screen reader follows.
  const place = route.slice(0, 2).join("/");
  useEffect(() => {
    if (first.current) first.current = false;
    else {
      scrollTo(0, 0);
      main.current?.focus({ preventScroll: true });
    }
  }, [place]);
  useEffect(() => {
    const name = main.current?.querySelector("h1")?.textContent;
    document.title = (status.waiting.length ? "(" + status.waiting.length + ") " : "") + (name ? name + " · " : "") + "Trine";
  });

  const section = route[0] === "changes" && !status.waiting.some((c) => String(c.id) === route[1]) ? "activity" : route[0];
  const here = (p: string) => (p === "/" ? path === "/" || section === "changes" || (phone && section === "apps") : section === p.slice(1));
  const nav = pages.map((p) => (
    <a key={p.path} className="nav-item" href={p.path} aria-current={here(p.path) ? "page" : undefined}>
      <Glyph d={p.glyph} />
      <span>{p.name}</span>
      {p.path === "/" && status.waiting.length > 0 && (
        <em className="alert">
          {status.waiting.length}
          <span className="sr"> waiting for you</span>
        </em>
      )}
    </a>
  ));
  return (
    <div className="shell">
      <a
        className="skip"
        href="#main"
        onClick={(e) => {
          // On a phone the page's place comes after #, so this must not go there.
          e.preventDefault();
          main.current?.focus();
        }}
      >
        Skip to the page
      </a>
      {phone ? (
        <header className="topbar">
          <a href="/" aria-label="Trine, home">
            <Mark />
          </a>
          <Menu phone />
        </header>
      ) : (
        <aside>
          <a className="home" href="/" aria-label="Trine, home">
            <Mark />
          </a>
          <nav aria-label="Main">{nav}</nav>
          <nav aria-label="Installed apps" className="installed">
            <span className="caption">Installed</span>
            {status.apps
              .filter((a) => a.health !== "removed")
              .map((a) => {
                const h = a.change !== null ? { word: "Working", tone: "off" } : healthWord[a.health];
                return (
                  <a
                    key={a.name}
                    className={"nav-item app " + h.tone}
                    href={appLink(a.name)}
                    aria-current={route[0] === "apps" && route[1] === a.name ? "page" : undefined}
                  >
                    <AppIcon name={a.name} size={24} />
                    <span>{a.title}</span>
                    {h.tone === "ok" ? <i className="dot" role="img" aria-label="Healthy" /> : <small>{h.word}</small>}
                  </a>
                );
              })}
          </nav>
          <div className="foot">
            <Menu />
          </div>
        </aside>
      )}
      <div className="body">
        <div className="banners">
          {lost !== null && (
            <div className="banner warn" role="alert">
              <span>
                <strong>Trine isn’t answering.</strong> {lost ? "This is how things were " + when(lost / 1000) + "." : ""} Check that your server is on.
              </span>
              <Button onClick={refresh}>Try again</Button>
            </div>
          )}
          {notice && (
            <div className="banner warn" role="alert">
              <span>
                <Says>{notice.text}</Says>{" "}
                {notice.href && (
                  <a href={notice.href} onClick={() => setNotice(null)}>
                    See what happened
                  </a>
                )}
              </span>
              <Button kind="icon" aria-label="Dismiss" onClick={() => setNotice(null)}>
                <Glyph d={glyphs.close} />
              </Button>
            </div>
          )}
        </div>
        <main ref={main} id="main" tabIndex={-1}>
          {children}
        </main>
      </div>
      {phone && (
        <nav aria-label="Main" className="bottombar">
          {nav}
        </nav>
      )}
      <div role="status">{toast && <p className="toast">{toast}</p>}</div>
      {dialog}
    </div>
  );
}
