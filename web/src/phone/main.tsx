// The page for a phone, tablet or computer of the owner's: the same dashboard, on a website instead of on their server. It finds
// the server over iroh, so it works from anywhere and the website learns nothing.
import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { Page } from "../Page";
import { useRoute } from "../route";
import { Shell } from "../shell";
import { Provider, useTrine } from "../state";
import { way } from "../way";
import "../style.css";
import { Arrive, AtTheGate, Offer, iPhone } from "./Arrive";
import { Family } from "./Family";
import { Opened } from "./Opened";
import { held } from "./lock";
import "./phone.css";
import { onPhone } from "./way";

Object.assign(way, onPhone);
// An iPhone's icon should keep the address it was made from, which a manifest would replace.
if (iPhone) document.querySelector("link[rel=manifest]")?.remove();

/** The website has the newest page. A server can be older, or newer than what the device still had. */
function Versions() {
  const theirs = useTrine().status.version;
  const [mine, server] = [VERSION, theirs].map((v) => v.split(".").slice(0, 2).map(Number));
  const older = server[0] - mine[0] || server[1] - mine[1];
  if (!older) return null;
  return (
    <p className="mute small">
      {older < 0
        ? `Your server has Trine ${theirs}, and this page is made for ${VERSION}. If something here doesn’t work, update your server.`
        : `Your server has a newer Trine than this page. Load the page again to get the new one.`}
    </p>
  );
}
function Frame() {
  const { status } = useTrine();
  const [page, app] = useRoute();
  if (page === "open" && app) return <Opened key={app} name={app} apps={status.apps} owner />;
  return (
    <Shell>
      {!page && <Offer />}
      <Page />
      <Versions />
    </Shell>
  );
}
const Owner = () => (
  <Provider gate={(gate) => <AtTheGate gate={gate} />}>
    <Frame />
  </Provider>
);
const Whose = () => (held()?.family ? <Family /> : <Owner />);
createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <Arrive>
      <Whose />
    </Arrive>
  </StrictMode>,
);
