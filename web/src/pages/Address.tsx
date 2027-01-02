import { useState, type ReactNode } from "react";
import type { Status } from "../api";
import { glyphs } from "../art";
import { useTrine } from "../state";
import { Button, Field, Glyph, Input, Question, Says } from "../ui";

const FREE = ".duckdns.org";
const HERE = "localhost";

/** Whether the server has an address that other devices at home can open. */
export const opensAtHome = ({ proxy, served }: Status["address"]) => proxy || !!served;

/** Where people open this dashboard and the apps. */
export function Address() {
  const { status, show, lost } = useTrine();
  const { url, proxy, served } = status.address;
  const home = opensAtHome(status.address);
  const wrong = served?.problem ?? (served && served.found === false ? "Your router hides it." : null);
  return (
    <div className="between">
      <p className={"backup " + (wrong ? "warn" : "mute")}>
        <Glyph d={wrong ? glyphs.alert : glyphs.home} />
        <span>
          {!home && "Only this server itself, and the phones, tablets and computers you connected, can open your apps."}
          {home && (
            <>
              {proxy ? "Your own web proxy answers at " : "Everyone at home opens this server at "}
              <a href={url}>{url.replace("https://", "")}</a>.
            </>
          )}
          {wrong && (
            <>
              {" "}
              <Says>{wrong}</Says>
            </>
          )}
        </span>
      </p>
      <span className="actions">
        {home && (
          <Button disabled={lost !== null} onClick={() => show(<TakeBack />)}>
            Take it back
          </Button>
        )}
        <ChooseAddress>{home ? "Change the address" : "Open it to everyone at home"}</ChooseAddress>
      </span>
    </div>
  );
}
export function ChooseAddress({ children }: { children: ReactNode }) {
  const { show, lost } = useTrine();
  return (
    <Button kind="outline" disabled={lost !== null} onClick={() => show(<Choose />)}>
      {children}
    </Button>
  );
}
/** The token is typed on the page of the change, together with what the change does. */
function Choose() {
  const { change } = useTrine();
  const [typed, setTyped] = useState("");
  const plain = typed
    .trim()
    .toLowerCase()
    .replace(/^https?:\/\//, "")
    .replace(/\/.*$/, "");
  const name = plain && !plain.includes(".") ? plain + FREE : plain;
  return (
    <Question
      title="An address for your home"
      body="Phones and computers at home then open your apps in their browser, with nothing to install. Nobody away from home gets in. It’s free."
      word="Go on"
      ready={name !== ""}
      run={() => change({ do: "address", name })}
    >
      <ol className="numbered">
        <li>
          <p>
            Open{" "}
            <a href="https://www.duckdns.org" target="_blank" rel="noreferrer">
              duckdns.org
            </a>
            , sign in and add a name of your own. Keep that page open.
          </p>
        </li>
        <li>
          <p>Type the name here. Next, Trine shows what will change and asks for the token from that page.</p>
        </li>
      </ol>
      <Field label="Your name there" hint={name ? "Your server will be at https://" + name : "Such as ana" + FREE}>
        <Input required autoFocus maxLength={100} value={typed} onChange={(e) => setTyped(e.target.value)} />
      </Field>
    </Question>
  );
}
function TakeBack() {
  const { change } = useTrine();
  return (
    <Question
      title="Take the address back?"
      body="Then only this server itself, and the phones, tablets and computers you connected, can open your apps. Apps that know their address restart."
      word="Take it back"
      danger
      run={() => change({ do: "address", name: HERE })}
    />
  );
}
