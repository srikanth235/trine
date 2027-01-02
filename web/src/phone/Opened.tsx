import { useEffect, useState } from "react";
import { glyphs } from "../art";
import { AppIcon, Button, Glyph, appLink } from "../ui";
import { closeApp, openApp, quiet, type Shown } from "./window";
import { shows } from "./way";

type App = { name: string; called: string };
/** Why there is no app to see, and what helps. `NAME` is the app. Only the owner can follow the link. */
const says: Record<Exclude<Shown, "open" | "opening">, { title: string; text: string; link?: [string, string]; again?: true }> = {
  stopped: { title: "NAME isn’t running", text: "Start it in Trine, or see there what is wrong with it.", link: ["See how it is", "app"] },
  refused: { title: "You can’t open NAME", text: "It is for other people here. An admin decides who that is.", link: ["See who opens it", "/people"] },
  nobody: {
    title: "Nobody is signed in to NAME",
    text: "Trine signs you in to it as one of the people of your server. Either you aren’t among them yet, or Pocket ID isn’t running.",
    link: ["See who is there", "/people"],
  },
  away: { title: "Your server isn’t answering", text: "It may be off, or this device may be offline.", again: true },
  elsewhere: { title: "Another tab shows an app", text: "This browser has Trine open twice, and shows one app at a time. Go back to Trine in the other tab first.", again: true },
  never: { title: "This browser can’t show apps here", text: "The page that shows them didn’t load. It needs an up-to-date browser, and the internet the first time.", again: true },
};

/** One app, on the whole screen. */
export function Opened({ name, apps, owner = false }: { name: string; apps: App[]; owner?: boolean }) {
  const [turn, setTurn] = useState(0);
  const [ready, setReady] = useState(-1);
  const [shown, setShown] = useState<Shown>("opening");
  const called = apps.find((app) => app.name === name)?.called ?? name;
  useEffect(() => {
    let here = true;
    setShown("opening");
    openApp(name, (shown) => here && setShown(shown)).then(
      () => here && setReady(turn),
      () => {},
    );
    return () => {
      here = false;
      void closeApp();
    };
  }, [name, turn]);
  useEffect(() => {
    document.title = called + " · Trine";
  }, [called]);
  const [slow, setSlow] = useState(false);
  useEffect(() => {
    setSlow(false);
    if (shown !== "opening") return;
    const soon = setTimeout(() => setSlow(true), 5000);
    return () => clearTimeout(soon);
  }, [shown]);
  const again = () => setTurn((n) => n + 1);
  const why = shown !== "open" && shown !== "opening" && says[shown];
  return (
    <div className="window">
      <header>
        <a href="/">
          <Glyph d={glyphs.back} />
          Trine
        </a>
        <h1>{called}</h1>
        <Button kind="icon" aria-label={"Load " + called + " again"} onClick={again}>
          <Glyph d={glyphs.restart} />
        </Button>
      </header>
      <main>
        {/* A new frame each time, so that nothing of the last one is left. No other window: what an app
            opened there would still be there when the next app comes. */}
        {ready === turn && !why && (
          <iframe
            key={turn}
            title={called}
            src={shows + "/"}
            sandbox="allow-scripts allow-same-origin allow-forms allow-modals allow-downloads"
            allow="cross-origin-isolated; fullscreen; clipboard-write; autoplay; picture-in-picture"
            onLoad={({ currentTarget: frame }) => {
              // Mostly the page says before this that there is something to see. This one shows nothing yet.
              void quiet().then(() => frame.isConnected && setShown((now) => (now === "opening" ? "open" : now)));
            }}
          />
        )}
        {shown === "opening" && (
          <div role="status">
            <AppIcon name={name} size={72} />
            <p>Opening {called}…</p>
            {slow && <p>The first time can take a minute or two. After that it’s quicker.</p>}
          </div>
        )}
        {why && (
          <div role="alert">
            <AppIcon name={name} size={72} />
            <h2>{why.title.replace("NAME", called)}</h2>
            <p>{why.text}</p>
            {why.again && (
              <Button kind="primary" onClick={again}>
                Try again
              </Button>
            )}
            {owner && why.link && (
              <a className="btn primary" href={why.link[1] === "app" ? appLink(name) : why.link[1]}>
                {why.link[0]}
              </a>
            )}
          </div>
        )}
      </main>
    </div>
  );
}
