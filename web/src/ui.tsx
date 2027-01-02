import { useEffect, useId, useRef, useState, type ButtonHTMLAttributes, type InputHTMLAttributes, type ReactNode } from "react";
import { Dialog } from "@base-ui/react/dialog";
import { SignedOut, type Actor, type App, type Usage } from "./api";
import { glyphs, lookOf, type Look } from "./art";
import { link } from "./route";
import { useTrine } from "./state";
import { way } from "./way";
import { healthWord, plainly, share, size as sized, who, yourPhone } from "./words";

export const Glyph = ({ d, size = 18 }: { d: string; size?: number }) => (
  <svg className="glyph" aria-hidden width={size} height={size} viewBox="0 0 20 20">
    <path d={d} />
  </svg>
);
/** Three points in easy harmony: the server on top, a device of the owner's and their chat app.
    The same dots are in `public/icon.svg` and the icons of the page for connected devices. */
export const Logo = ({ size = 26 }: { size?: number }) => {
  // Small, the dots need more of the room, and whole pixels.
  const [r, top, base, side] = size < 24 ? [12, 14, 50, 20] : [9.21, 14.24, 44.68, 17.57];
  return (
    <svg className="logo" aria-hidden width={size} height={size} viewBox="0 0 64 64">
      <circle cx="32" cy={top} r={r} />
      <circle cx={32 - side} cy={base} r={r} />
      <circle cx={32 + side} cy={base} r={r} />
    </svg>
  );
};
export const Mark = () => (
  <span className="mark">
    <Logo />
    <span>Trine</span>
  </span>
);
export const Shapes = ({ look }: { look: Look }) => (
  <>
    <path d={look.a} fill={look.aFill} fillRule="evenodd" />
    <path
      d={look.b}
      fill={look.stroke ? "none" : look.bFill}
      stroke={look.stroke ? look.bFill : "none"}
      strokeWidth={look.stroke}
      strokeLinecap="round"
      strokeLinejoin="round"
    />
  </>
);
export function AppIcon({ name, size }: { name: string; size: number }) {
  const look = lookOf(name);
  return (
    <svg className="app-icon" aria-hidden viewBox="0 0 100 100" style={{ width: size, height: size, backgroundColor: look.tile }}>
      {"letter" in look ? (
        <text x="50" y="68" textAnchor="middle" fill="#fff" className="letter-icon">
          {look.letter}
        </text>
      ) : (
        <Shapes look={look} />
      )}
    </svg>
  );
}
type Kind = "primary" | "soft" | "outline" | "danger" | "link" | "icon";
export const Button = ({ kind = "soft", className = "", ...rest }: ButtonHTMLAttributes<HTMLButtonElement> & { kind?: Kind }) => (
  <button type="button" className={"btn " + kind + " " + className} {...rest} />
);
export const Field = ({ label, children, hint }: { label: ReactNode; children: ReactNode; hint?: ReactNode }) => (
  <label className="field">
    <span>{label}</span>
    {hint && <small>{hint}</small>}
    {children}
  </label>
);
export const Input = (p: InputHTMLAttributes<HTMLInputElement>) => <input autoComplete="off" autoCapitalize="none" spellCheck={false} {...p} />;
/** A field for a password or another secret, with a button that shows what was typed. It is its own `Field`:
    inside one, the button's name would be part of the field's. */
export function Password({ label, hint, ...rest }: InputHTMLAttributes<HTMLInputElement> & { label: ReactNode; hint?: ReactNode }) {
  const id = useId();
  const input = useRef<HTMLInputElement>(null);
  const [shown, setShown] = useState(false);
  // A browser only offers to keep a password that is hidden when it is sent.
  useEffect(() => {
    const form = input.current?.form;
    const hide = () => setShown(false);
    form?.addEventListener("submit", hide);
    return () => form?.removeEventListener("submit", hide);
  }, []);
  return (
    <div className="field">
      <label htmlFor={id}>
        <span>{label}</span>
        {hint && <small>{hint}</small>}
      </label>
      <div className="password">
        <input ref={input} autoComplete="off" autoCapitalize="none" autoCorrect="off" spellCheck={false} {...rest} id={id} type={shown ? "text" : "password"} />
        {/* The keyboard of a phone stays open as long as the field has the focus. */}
        <button type="button" onMouseDown={(e) => e.preventDefault()} onClick={() => setShown(!shown)}>
          {shown ? "Hide" : "Show"}
          <span className="sr"> {label}</span>
        </button>
      </div>
    </div>
  );
}
export const Facts = ({ rows }: { rows: [string, ReactNode][] }) => (
  <dl className="facts">
    {rows.map(([k, v]) => (
      <div key={k}>
        <dt>{k}</dt>
        <dd>{v}</dd>
      </div>
    ))}
  </dl>
);
/** Trine's own sentences put names and values in backticks. */
export const Says = ({ children }: { children: string }) => (
  <>
    {plainly(children)
      .split("`")
      .map((part, i) => (i % 2 ? <code key={i}>{part}</code> : part))}
  </>
);
export const Problem = ({ children }: { children: string }) =>
  children ? (
    <p role="alert" className="problem">
      <Says>{children}</Says>
    </p>
  ) : null;
/** The app can be healthy while its page can't be used at this server's address. */
export const PageProblem = ({ name, children }: { name: string; children?: string | null }) =>
  children ? (
    <section className="needs-you">
      <p>
        <Says>{children}</Says>
      </p>
      <Tell>{"Help me give my Trine server an https address at home, so that I can use the app " + name + "."}</Tell>
    </section>
  ) : null;
export const Back = ({ to, children }: { to: string; children: ReactNode }) => (
  <a className="back" href={to}>
    <Glyph d={glyphs.back} size={16} />
    {children}
  </a>
);
/** An app's website comes from its file. The address is what is shown, so it can't pretend. */
export function Website({ address }: { address: string }) {
  const url = URL.canParse(address) ? new URL(address) : null;
  if (url?.protocol !== "https:") return <>{plainly(address)}</>;
  return (
    <a href={url.href} target="_blank" rel="noopener noreferrer">
      {url.host}
    </a>
  );
}
export const HealthWord = ({ app }: { app: App }) => {
  const h = app.change !== null ? { word: "Working", tone: "off" } : healthWord[app.health];
  return (
    <span className={"health " + h.tone}>
      <i aria-hidden />
      {h.word}
    </span>
  );
};
/** An app has an address on the owner's network only, which a connected device may not be on. So there it opens inside
    Trine, where nobody needs Pocket ID's own page. */
export function OpenApp({ app, kind = "outline" }: { app: App; kind?: Kind }) {
  if (!way.opens || !app.url || app.health !== "healthy") return null;
  if (!way.onPhone)
    return (
      <a className={"btn " + kind} href={app.url} target="_blank" rel="noopener noreferrer" aria-label={"Open " + app.called + " in a new tab"}>
        Open
      </a>
    );
  return app.name === "pocket-id" ? null : (
    <a className={"btn " + kind} href={link("open", app.name)} aria-label={"Open " + app.called}>
      Open
    </a>
  );
}

export function Meter({ label, use }: { label: string; use: Usage }) {
  const part = share(use);
  return (
    <div className="meter-box">
      <div className="between">
        <strong>{label}</strong>
        <span className="mute">
          {sized(use.used_mib)} of {sized(use.total_mib)}
        </span>
      </div>
      <div
        className={"meter" + (part >= 90 ? " high" : "")}
        role="meter"
        aria-label={label}
        aria-valuenow={part}
        aria-valuemin={0}
        aria-valuemax={100}
        aria-valuetext={part + "%"}
      >
        <i style={{ width: part + "%" }} />
      </div>
    </div>
  );
}
/** Who did it, with a sign that tells the owner, an agent and Trine apart. */
export const By = ({ by }: { by: Actor }) => (
  <span className="by">
    {by.is === "trine" ? <Logo size={16} /> : <Glyph d={by.is === "agent" ? glyphs.agents : glyphs.person} size={16} />}
    <span>
      {who(by)}
      {by.is === "owner" && by.phone && " on " + yourPhone(by.phone)}
    </span>
  </span>
);
/** Words that Trine didn't write. They always look like this, so that they can't pass for Trine's. */
export const Quote = ({ from, children }: { from: string; children: string }) => (
  <figure className="quote">
    <figcaption>
      <Glyph d={glyphs.agents} size={16} />
      {from}
    </figcaption>
    <blockquote dir="auto">{plainly(children)}</blockquote>
  </figure>
);

/** Whether it worked. Call it in the click itself, also when the text is still to come: Safari allows
    nothing later. */
export async function copyText(text: string | Promise<string>) {
  try {
    if (typeof text === "string") await navigator.clipboard.writeText(text);
    else await navigator.clipboard.write([new ClipboardItem({ "text/plain": text.then((t) => new Blob([t], { type: "text/plain" })) })]);
    return true;
  } catch {
    // Browsers only offer the clipboard on https and localhost.
    const area = document.createElement("textarea");
    area.value = await text;
    (document.querySelector("[role=dialog]") ?? document.body).append(area);
    area.select();
    const copied = document.execCommand("copy");
    area.remove();
    return copied;
  }
}
export function CopyButton({
  text,
  label,
  children = "Copy",
  kind,
}: {
  text: string | (() => Promise<string>);
  label?: string;
  children?: string;
  kind?: Kind;
}) {
  const { say } = useTrine();
  return (
    <Button
      kind={kind}
      aria-label={label}
      onClick={async () => {
        try {
          const copied = await copyText(typeof text === "string" ? text : text());
          say(copied ? "Copied." : "This browser didn’t let Trine copy it. Select it and copy it yourself.");
        } catch (e) {
          if (!(e instanceof SignedOut)) say((e as Error).message);
        }
      }}
    >
      {children}
    </Button>
  );
}
/** A sentence for the owner to give to their agent. */
export const Tell = ({ children, label = "Ask your agent" }: { children: string; label?: string }) => (
  <div className="tell">
    <span>
      <small>{label}</small>
      {children}
    </span>
    <CopyButton text={children} label={"Copy: " + children} />
  </div>
);
/** Commands to paste into a terminal. */
/** `read` is for what someone reads off one screen and types on another. */
export const Command = ({ children, read = false }: { children: string; read?: boolean }) => (
  <div className={read ? "command read" : "command"}>
    <pre tabIndex={0}>{children}</pre>
    <CopyButton text={children} label="Copy the command" />
  </div>
);

/** Rows of `1` for dark and `0` for light, margin included, as the engine draws them for a camera. */
export const Picture = ({ rows, label }: { rows: string[]; label: string }) => (
  <svg className="qr" role="img" aria-label={label} viewBox={`0 0 ${rows.length} ${rows.length}`} shapeRendering="crispEdges">
    <rect width="100%" height="100%" fill="white" />
    <path fill="black" d={rows.flatMap((row, y) => [...row].map((bit, x) => (bit === "1" ? `M${x} ${y}h1v1h-1z` : ""))).join("")} />
  </svg>
);

/** A question with one answer. It stays open with the reason if Trine refuses. */
export function Question({
  title,
  icon,
  body,
  word,
  danger,
  ready = true,
  run,
  children,
}: {
  title: string;
  icon?: ReactNode;
  body: ReactNode;
  word: string;
  danger?: boolean;
  ready?: boolean;
  run: () => Promise<unknown>;
  children?: ReactNode;
}) {
  const { show } = useTrine();
  const [sending, setSending] = useState(false);
  const [error, setError] = useState("");
  const close = () => !sending && show(null);
  return (
    <Dialog.Root open onOpenChange={(open) => !open && close()}>
      <Dialog.Portal>
        <Dialog.Backdrop className="backdrop" />
        <Dialog.Popup className="dialog">
          <form
            autoComplete="off"
            onSubmit={async (e) => {
              e.preventDefault();
              setError("");
              setSending(true);
              try {
                await run();
                show(null);
              } catch (e) {
                if (e instanceof SignedOut) return;
                setError((e as Error).message);
                setSending(false);
              }
            }}
          >
            <div className="dialog-head">
              {icon}
              <Dialog.Title>{title}</Dialog.Title>
            </div>
            <Dialog.Description render={<div className="mute" />}>{body}</Dialog.Description>
            {children}
            <Problem>{error}</Problem>
            <div className="dialog-foot">
              <Button disabled={sending} onClick={close}>
                Cancel
              </Button>
              <Button type="submit" kind="primary" className={danger ? "destructive" : ""} disabled={!ready || sending}>
                {sending ? "Working…" : word}
              </Button>
            </div>
          </form>
        </Dialog.Popup>
      </Dialog.Portal>
    </Dialog.Root>
  );
}

/** The lines that differ, with three around them. Without `before`, the file as it is. */
export function FileText({ before, file, label }: { before?: string | null; file: string; label: string }) {
  const id = useId();
  const lines = before == null ? file.split("\n").map((text) => ({ is: " ", text })) : compare(before.split("\n"), file.split("\n"));
  const near = lines.map((_, i) => before == null || lines.slice(Math.max(0, i - 3), i + 4).some((l) => l.is !== " "));
  return (
    <div className="file" role="region" aria-labelledby={id} tabIndex={0}>
      <span id={id} hidden>
        {label}
      </span>
      {lines.map((l, i) =>
        near[i] ? (
          <div key={i} className={l.is === "+" ? "added" : l.is === "-" ? "gone" : ""}>
            {before != null && <span aria-hidden>{l.is}</span>}
            {l.is !== " " && <span className="sr">{l.is === "+" ? "Added: " : "Removed: "}</span>}
            <code>{plainly(l.text) || " "}</code>
          </div>
        ) : near[i - 1] || i === 0 ? (
          <div key={i} className="skipped">
            …
          </div>
        ) : null,
      )}
    </div>
  );
}
function compare(a: string[], b: string[]) {
  let start = 0;
  while (start < a.length && start < b.length && a[start] === b[start]) start++;
  let end = 0;
  while (end < a.length - start && end < b.length - start && a[a.length - 1 - end] === b[b.length - 1 - end]) end++;
  const [x, y] = [a.slice(start, a.length - end), b.slice(start, b.length - end)];
  // same[i][j] is how many lines the rest of both have in common.
  const same = Array.from({ length: x.length + 1 }, () => new Uint16Array(y.length + 1));
  for (let i = x.length - 1; i >= 0; i--)
    for (let j = y.length - 1; j >= 0; j--) same[i][j] = x[i] === y[j] ? same[i + 1][j + 1] + 1 : Math.max(same[i + 1][j], same[i][j + 1]);
  const out = a.slice(0, start).map((text) => ({ is: " ", text }));
  let [i, j] = [0, 0];
  while (i < x.length || j < y.length) {
    if (i < x.length && j < y.length && x[i] === y[j]) out.push({ is: " ", text: x[(j++, i++)] });
    else if (i < x.length && (j === y.length || same[i + 1][j] >= same[i][j + 1])) out.push({ is: "-", text: x[i++] });
    else out.push({ is: "+", text: y[j++] });
  }
  return [...out, ...a.slice(a.length - end).map((text) => ({ is: " ", text }))];
}
export const appLink = (name: string, tab = "") => link("apps", name, tab);
