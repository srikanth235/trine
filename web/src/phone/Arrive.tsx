import { useEffect, useRef, useState, type ReactNode } from "react";
import { Refused, ask } from "../api";
import { refresh, type Gate } from "../state";
import { Button, Field, Input, Problem, copyText } from "../ui";
import { Step, finger, homeScreen, joined } from "./Step";
import { CantLock, canLock, forget, passkey, standing, startOver, unlock } from "./lock";
import { Nobody, OwnRelay, connect, find, on, warmUp } from "./way";

export const iPhone = /iPhone|iPad|iPod/.test(navigator.userAgent) || (/Mac/.test(navigator.userAgent) && navigator.maxTouchPoints > 1);
export const installed = matchMedia("(display-mode: standalone)").matches || (navigator as { standalone?: boolean }).standalone === true;

// ---- What the address brings: `#pair=CODE` from the server's screen, or `#/changes/17` from a chat.
const [usedCode, wanted] = ["trine-used", "trine-wanted"];
const HOUR = 3600000;
const codeIn = (text: string) => /(?:^|#pair=)([A-Za-z0-9]{65,}(?:@\S+)?)$/.exec(text.trim())?.[1] ?? "";
/** The letters that the server shows beside the picture, however they are typed. The core's `code` says which. */
const isTyped = (text: string) => /^[BCDFGHJKLMNPQRSTVWXZ]{9}$/i.test(text.replace(/[\s-]/g, ""));
class Mistyped extends Error {}
/** What tells one code from another, without which server it is for. */
const start = (code: string) => code.slice(0, 16);
/** A code that worked is of no more use. An icon on an iPhone still brings it each time. */
const newCode = () => {
  const code = codeIn(location.hash);
  return start(code) === localStorage.getItem(usedCode) ? "" : code;
};
const changeAsked = () => /^#\/changes\/\d+$/.test(location.hash);
/**
 * Takes the code out of the address. If this phone was asked about a change before it was connected, that is
 * where it goes: scanning the code opened another page.
 */
function clean() {
  if (!location.hash.startsWith("#pair=")) return;
  const { path = "", at = 0 } = JSON.parse(localStorage.getItem(wanted) ?? "{}");
  localStorage.removeItem(wanted);
  history.replaceState(null, "", location.pathname + (Date.now() - at < HOUR ? path : ""));
}
const given = newCode();
// On an iPhone the icon on the home screen keeps this address, and nothing else of the browser's. So the
// code stays in it until the icon is there.
const keepFirst = iPhone && !installed && !!given && standing() === "new";
if (!keepFirst) clean();
if (standing() === "new" && changeAsked()) localStorage.setItem(wanted, JSON.stringify({ path: location.hash, at: Date.now() }));
if (given || standing() === "locked") warmUp(given);

const missed = (e: Error) => ["NotAllowedError", "AbortError"].includes(e.name);
const again = "That didn’t work. Try once more.";

/** What comes before the dashboard on a phone: connecting it once, and the owner's finger each time. */
export function Arrive({ children }: { children: ReactNode }) {
  const [, draw] = useState(0);
  const next = () => draw((n) => n + 1);
  const [code, setCode] = useState(given);
  const [gone, setGone] = useState(false);
  const [keep, setKeep] = useState(keepFirst);
  const [leaving, setLeaving] = useState(false);
  const [locks, setLocks] = useState(true);
  useEffect(() => {
    on.shutOut = () => {
      setCode("");
      setGone(true);
    };
    const moved = () => {
      const code = newCode();
      clean();
      if (code) setCode(code);
      next();
    };
    addEventListener("hashchange", moved);
    void canLock().then(setLocks);
    return () => removeEventListener("hashchange", moved);
  }, []);
  const at = standing();
  if (at === "open") return children;
  if (at === "locked" && leaving)
    return (
      <Step
        title="Forget this server?"
        art={joined}
        act="Forget it"
        run={async () => {
          forget();
          setLeaving(false);
        }}
        other={["Keep it", () => setLeaving(false)]}
      >
        This phone can’t open Trine any more then, until you connect it again with a new code.
      </Step>
    );
  if (at === "locked")
    return (
      <Step
        title="Welcome back"
        art={finger}
        act="Open with fingerprint"
        run={() => unlock().then(next)}
        why={(e) => (missed(e) ? again : "This phone can’t open what it kept. Forget this server, then connect it again.")}
        other={["Forget this server", () => setLeaving(true)]}
      >
        Your fingerprint or face opens Trine.
      </Step>
    );
  if (!navigator.maxTouchPoints)
    return (
      <Step title="This page is for your phone" art={joined}>
        <p>
          {changeAsked()
            ? "Open this link on the phone that is connected to your server. On this computer, decide in your server’s dashboard instead."
            : "Open it on the phone that you want to connect to your server. The dashboard shows a code for it under Agents."}
        </p>
      </Step>
    );
  if (code && !locks) return <NoLock code={code} />;
  if (code && keep)
    return (
      <Step
        title="Keep Trine on your home screen"
        art={homeScreen}
        other={[
          "Go on in the browser instead",
          () => {
            clean();
            setKeep(false);
          },
        ]}
      >
        <ol className="keep">
          <li>
            <span>
              Tap <strong>Share</strong> in your browser
            </span>
          </li>
          <li>
            <span>
              Choose <strong>Add to Home Screen</strong>
            </span>
          </li>
          <li>
            <span>Open Trine from its new icon</span>
          </li>
        </ol>
      </Step>
    );
  if (code)
    return (
      <Step
        title="Connect this phone to your server"
        art={joined}
        act="Connect with fingerprint"
        doing="Connecting…"
        run={async () => {
          await connect(code).catch((e) => {
            if (e instanceof CantLock) setLocks(false);
            throw e;
          });
          localStorage.setItem(usedCode, start(code));
          setGone(false);
          setCode("");
        }}
        why={(e) => {
          if (missed(e)) return again;
          if (e instanceof OwnRelay)
            return "Your server has a relay of its own, which this page doesn’t know. Make a copy of the page for your relay, put it on a website of yours and set `phone_page` to it.";
          if (e.name === "Stranger") return "That code was used already, or its ten minutes are over. Get a new one where you got this one.";
          if (e.name === "Refused") return e.message;
          return "This phone couldn’t get to your server. See that both are online and that the code isn’t older than ten minutes, then try again.";
        }}
        other={[
          "Use another code",
          () => {
            startOver();
            setCode("");
          },
        ]}
      >
        <p>You do this once. After that it works wherever you are, and only your phone and your server can read what they say.</p>
        <p>Your fingerprint or face locks it.</p>
      </Step>
    );
  return <Scan gone={gone} found={setCode} />;
}

function NoLock({ code }: { code: string }) {
  const [copied, setCopied] = useState(false);
  return (
    <Step
      title="This browser can’t lock Trine"
      art={finger}
      act={copied ? "Copied" : "Copy the link"}
      run={async () => {
        await copyText(location.origin + location.pathname + "#pair=" + code);
        setCopied(true);
      }}
    >
      <p>Trine opens with your fingerprint or face, and this browser can’t use them for that.</p>
      <p>
        Open the same link in {iPhone ? "Safari" : "Chrome"}. Your phone needs current software and a screen lock. The code hasn’t been used, so it still works.
      </p>
    </Step>
  );
}

function Scan({ gone, found }: { gone: boolean; found: (code: string) => void }) {
  const [looking, setLooking] = useState(false);
  const [typed, setTyped] = useState("");
  const [error, setError] = useState("");
  const video = useRef<HTMLVideoElement>(null);
  useEffect(() => {
    if (!looking) return;
    let stream: MediaStream | null = null;
    let timer = 0;
    let over = false;
    const stop = () => stream?.getTracks().forEach((track) => track.stop());
    const look = async () => {
      const [{ default: read }, seen] = await Promise.all([
        import("jsqr"),
        navigator.mediaDevices.getUserMedia({ video: { facingMode: "environment" } }),
      ]);
      stream = seen;
      if (over) return stop();
      const v = video.current!;
      v.srcObject = stream;
      await v.play();
      const canvas = document.createElement("canvas").getContext("2d", { willReadFrequently: true })!;
      timer = window.setInterval(() => {
        if (!v.videoWidth) return;
        const [width, height] = [640, Math.round((640 * v.videoHeight) / v.videoWidth)];
        Object.assign(canvas.canvas, { width, height });
        canvas.drawImage(v, 0, 0, width, height);
        const code = codeIn(read(canvas.getImageData(0, 0, width, height).data, width, height)?.data ?? "");
        if (code) found(code);
      }, 200);
    };
    look().catch(() => {
      if (over) return;
      setLooking(false);
      setError("The camera can’t be used here. Type the code instead.");
    });
    return () => {
      over = true;
      clearInterval(timer);
      stop();
    };
  }, [looking]);
  const asked = changeAsked();
  return (
    <Step
      title={gone ? "This phone was disconnected" : asked ? "This phone isn’t connected yet" : "Scan the code on your server"}
      art={looking ? <video ref={video} className="scan" aria-label="What the camera sees" muted playsInline /> : joined}
      act={typed ? "Find my server" : looking ? undefined : "Open the camera"}
      doing="Looking for your server…"
      run={async () => {
        if (!typed) return setLooking(true);
        if (!isTyped(typed)) throw new Mistyped();
        found(await find(typed));
      }}
      why={(e) => {
        if (e instanceof Mistyped) return "A code has nine letters and no digits, such as KWM-TRQ-XPD. Look at it again on your server.";
        if (e instanceof Nobody)
          return "No server has this code. Look at its letters again. If they are right, it was used or its ten minutes are over: get a new one where you got this one.";
        return "This device couldn’t get online to look for your server. Try again in a moment.";
      }}
      fields={
        <>
          <Problem>{error}</Problem>
          <Field label="Or type the code" hint="Nine letters, shown with the picture. The link works here too.">
            <Input
              className="code"
              placeholder="KWM-TRQ-XPD"
              autoCapitalize="characters"
              autoCorrect="off"
              enterKeyHint="go"
              value={typed}
              onChange={(e) => {
                const link = codeIn(e.target.value);
                if (link) found(link);
                else setTyped(e.target.value);
              }}
            />
          </Field>
        </>
      }
    >
      {gone && <p>It was removed on your server. To use it again, get a new code there.</p>}
      {asked && !gone && iPhone && !installed && (
        <p>Is Trine on your home screen? Then open it from there. The change waits for you on its first page.</p>
      )}
      <p>
        {asked && !gone ? (iPhone && !installed ? "If not, connect this phone first. " : "Connect it, and you get to the change. ") : ""}
        In your server’s dashboard, open Agents and choose “Connect your phone”. Then scan the code it shows.
      </p>
    </Step>
  );
}

/** In place of the dashboard while there is nothing to show yet. */
export function AtTheGate({ gate }: { gate: Gate }) {
  const [password, setPassword] = useState("");
  const [code, setCode] = useState("");
  const [asksCode, setAsksCode] = useState(false);
  if (gate.is === "connecting")
    return (
      <Step title="One moment…" art={joined}>
        <p role="status">Finding your server.</p>
      </Step>
    );
  if (gate.is === "unreachable")
    return (
      <Step title="Your server isn’t answering" art={joined} act="Try again" run={refresh}>
        It may be off, or your phone may be offline. This page keeps trying.
      </Step>
    );
  return (
    <Step
      title="Sign in"
      act="Sign in"
      run={async () => {
        try {
          await ask("done", { op: "sign_in_phone", password, owner_code: code || undefined, passkey: passkey() });
        } catch (e) {
          setCode("");
          // The password was right. The owner has an authenticator too.
          if (e instanceof Refused && e.code === "invalid" && !asksCode) return setAsksCode(true);
          throw e;
        }
        gate.enter("phone");
      }}
      fields={
        <>
          <input hidden readOnly autoComplete="username" value="owner" />
          <Field label="Your Trine password">
            <Input required type="password" autoComplete="current-password" value={password} onChange={(e) => setPassword(e.target.value)} />
          </Field>
          {asksCode && (
            <Field label="Authenticator or recovery code" hint="You set up an authenticator for your server, so it asks for a code too.">
              <Input autoFocus required autoComplete="one-time-code" value={code} onChange={(e) => setCode(e.target.value)} />
            </Field>
          )}
        </>
      }
    >
      <p>
        {gate.expired ? "You were signed out. Sign in to carry on." : "Your phone is connected. Sign in once with your password. From then on your fingerprint is enough."}
      </p>
    </Step>
  );
}

// ---- Once, on the first page: the home screen.
type Install = Event & { prompt: () => Promise<void> };
let install: Install | null = null;
let offered = () => {};
addEventListener("beforeinstallprompt", (e) => {
  e.preventDefault();
  install = e as Install;
  offered();
});
const declined = "trine-not-install";
export function Offer() {
  const [, draw] = useState(0);
  const done = () => {
    install = null;
    draw((n) => n + 1);
  };
  useEffect(() => {
    offered = () => draw((n) => n + 1);
    return () => void (offered = () => {});
  }, []);
  if (!install || installed || localStorage.getItem(declined)) return null;
  return (
    <section className="offer" aria-label="Home screen">
      <p>
        <strong>Keep Trine on your home screen?</strong> It opens like an app, and there’s nothing else to install.
      </p>
      <div className="actions">
        <Button kind="outline" onClick={() => void install?.prompt().finally(done)}>
          Add
        </Button>
        <Button
          onClick={() => {
            localStorage.setItem(declined, "1");
            done();
          }}
        >
          Not now
        </Button>
      </div>
    </section>
  );
}
