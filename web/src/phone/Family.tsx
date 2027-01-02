import { useEffect, useState } from "react";
import { on } from "../api";
import { useRoute } from "../route";
import { useAsk } from "../state";
import { AppIcon, Mark } from "../ui";
import { AtTheGate, Offer } from "./Arrive";
import { Opened } from "./Opened";
import { onPhone } from "./way";

/** The device of someone in the household: their apps, and nothing of the server. */
export function Family() {
  const { data } = useAsk("mine", {}, 15000);
  const [lost, setLost] = useState(false);
  const [page, app] = useRoute();
  useEffect(() => {
    on.answer = (reached) => setLost(!reached);
  }, []);
  useEffect(() => {
    if (page !== "open") document.title = "Trine";
  }, [page]);
  if (!data) return <AtTheGate gate={{ is: lost ? "unreachable" : "connecting", expired: false, enter: () => {} }} />;
  if (page === "open" && app) return <Opened key={app} name={app} apps={data.apps} />;
  return (
    <main className="family">
      <Mark />
      <h1>Hello, {data.called}</h1>
      {!data.apps.length && <p className="mute">There is no app for you yet. Ask whoever looks after the server.</p>}
      {!onPhone.opens && !!data.apps.length && <p className="mute">This page can’t show apps. Ask whoever looks after the server for the page that can.</p>}
      {onPhone.opens && (
        <ul>
          {data.apps.map(({ name, called }) => (
            <li key={name}>
              <a href={"/open/" + name}>
                <AppIcon name={name} size={64} />
                {called}
              </a>
            </li>
          ))}
        </ul>
      )}
      <Offer />
    </main>
  );
}
