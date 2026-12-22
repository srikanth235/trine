import { useState, type ButtonHTMLAttributes, type InputHTMLAttributes, type ReactNode } from "react";
import { Dialog } from "@base-ui/react/dialog";
import type { AppName, Point, VM } from "./api";
import { glyphs, lookOf } from "./art";
import { AuthError } from "./api";
import { address, clock, health, live, mib } from "./model";
import { go, link } from "./route";
import { useConsole, useOperate } from "./state";
import { RestartDialog, StopDialog } from "./dialogs";

export const Glyph = ({ d, size = 18 }: { d: string; size?: number }) => (
  <svg className="glyph" aria-hidden width={size} height={size} viewBox="0 0 20 20">
    <path d={d} />
  </svg>
);
export const Mark = () => (
  <span className="mark">
    <svg aria-hidden width="26" height="26" viewBox="0 0 40 40">
      <path d="M20 4L37 34H3Z" fill="#0B6B49" stroke="#0B6B49" strokeWidth="4" strokeLinejoin="round" />
      <circle cx="20" cy="24" r="5" fill="#fff" />
    </svg>
    <span>Trine</span>
  </span>
);
export function AppIcon({ app, id, size }: { app: AppName; id?: number; size: number }) {
  const l = lookOf(app, id);
  return (
    <svg className="app-icon" aria-hidden viewBox="0 0 100 100" style={{ width: size, height: size, backgroundColor: l.tile }}>
      <path d={l.a} fill={l.aFill} fillRule="evenodd" />
      <path
        d={l.b}
        fill={l.stroke ? "none" : l.bFill}
        stroke={l.stroke ? l.bFill : "none"}
        strokeWidth={l.stroke}
        strokeLinecap="round"
        strokeLinejoin="round"
      />
    </svg>
  );
}
type Kind = "primary" | "soft" | "outline" | "danger" | "link" | "icon";
export const Button = ({ kind = "soft", className = "", ...rest }: ButtonHTMLAttributes<HTMLButtonElement> & { kind?: Kind }) => (
  <button type="button" className={"btn " + kind + " " + className} {...rest} />
);
export const Chips = <T extends string>({ label, options, value, pick }: { label: string; options: readonly T[]; value: T; pick: (v: T) => void }) => (
  <div className="chips" role="group" aria-label={label}>
    {options.map((o) => (
      <button key={o} type="button" aria-pressed={o === value} onClick={() => pick(o)}>
        {o}
      </button>
    ))}
  </div>
);
export const Field = ({ label, children, hint }: { label: string; children: ReactNode; hint?: ReactNode }) => (
  <label className="field">
    <span>
      {label}
      {hint && <small>{hint}</small>}
    </span>
    {children}
  </label>
);
export const Input = (p: InputHTMLAttributes<HTMLInputElement>) => <input autoComplete="off" spellCheck={false} {...p} />;
export const Tick = ({ checked, change, disabled, children }: { checked: boolean; disabled?: boolean; change: (v: boolean) => void; children: ReactNode }) => (
  <label className="tick">
    <input type="checkbox" checked={checked} disabled={disabled} onChange={(e) => change(e.target.checked)} />
    {children}
  </label>
);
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
export const Problem = ({ children }: { children: ReactNode }) => (children ? <p role="alert" className="problem">{children}</p> : null);

export function HealthWord({ vm }: { vm: VM }) {
  const { work } = useConsole();
  const h = work?.id === vm.id ? { word: "Working", tone: "off" } : health(vm);
  return (
    <span className={"health " + h.tone}>
      <i aria-hidden />
      {h.word}
    </span>
  );
}
/** Opens a running app, or starts a stopped one. */
export function OpenOrStart({ vm, kind = "outline" }: { vm: VM; kind?: Kind }) {
  const { blocked, stale } = useConsole();
  const operate = useOperate();
  if (!live(vm))
    return (
      <Button kind={kind} aria-label={"Start " + vm.name} disabled={blocked} onClick={() => void operate(vm, "start")}>
        Start
      </Button>
    );
  if (vm.app === "Stalwart")
    return (
      <Button kind={kind} aria-label={"Open " + vm.name} disabled={!vm.healthy || stale} onClick={() => go("apps", vm.id, "mailbox")}>
        Open
      </Button>
    );
  if (!vm.healthy || stale)
    return (
      <Button kind={kind} aria-label={"Open " + vm.name} disabled>
        Open
      </Button>
    );
  return (
    <a className={"btn " + kind} href={address(vm)} target="_blank" rel="noopener noreferrer" aria-label={"Open " + vm.name + " in a new tab"}>
      Open
    </a>
  );
}
export function Controls({ vm }: { vm: VM }) {
  const { blocked, show } = useConsole();
  return (
    <>
      {live(vm) && (
        <>
          <Button kind="icon" title="Restart" aria-label={"Restart " + vm.name} disabled={blocked} onClick={() => show(<RestartDialog vm={vm} />)}>
            <Glyph d={glyphs.restart} size={17} />
          </Button>
          <Button kind="icon" title="Stop" aria-label={"Stop " + vm.name} disabled={blocked} onClick={() => show(<StopDialog vm={vm} />)}>
            <Glyph d={glyphs.stop} size={17} />
          </Button>
        </>
      )}
      <a className="btn icon" title="Logs" aria-label={"Logs for " + vm.name} href={link("apps", vm.id, "logs")}>
        <Glyph d={glyphs.logs} size={17} />
      </a>
    </>
  );
}

/** A question with one answer. Stays open with the reason if the Pi refuses. */
export function Ask({
  title,
  icon,
  body,
  fine,
  word,
  danger,
  ready = true,
  run,
  children,
}: {
  title: string;
  icon?: ReactNode;
  body: ReactNode;
  fine?: ReactNode;
  word: string;
  danger?: boolean;
  ready?: boolean;
  run: () => Promise<unknown> | void;
  children?: ReactNode;
}) {
  const { show, blocked } = useConsole();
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
                if (e instanceof AuthError) return;
                setError((e as Error).message);
                setSending(false);
              }
            }}
          >
            <div className="dialog-head">
              {icon}
              <Dialog.Title>{title}</Dialog.Title>
            </div>
            <Dialog.Description>{body}</Dialog.Description>
            {children}
            {fine && <p className="mute">{fine}</p>}
            <Problem>{error}</Problem>
            <div className="dialog-foot">
              <Button disabled={sending} onClick={close}>
                Cancel
              </Button>
              <Button type="submit" kind="primary" className={danger ? "destructive" : ""} disabled={!ready || sending || blocked}>
                {sending ? "Working…" : word}
              </Button>
            </div>
          </form>
        </Dialog.Popup>
      </Dialog.Portal>
    </Dialog.Root>
  );
}

/** One series of KiB readings. Gaps longer than `gap` break the line. */
export function Chart({
  title,
  value,
  sub,
  points,
  span,
  gap,
  top,
  from,
}: {
  title: string;
  value: string;
  sub: string;
  points: { time: number; y: number | null }[];
  span: number;
  gap: number;
  /** Top of the scale in GiB. */
  top: number;
  from: string;
}) {
  const [at, setAt] = useState<number | null>(null);
  const end = points.at(-1)?.time ?? 0;
  const max = top * 1048576;
  const xy = points
    .filter((p): p is { time: number; y: number } => p.y !== null && end - p.time <= span)
    .map((p) => ({ ...p, x: 400 - ((end - p.time) * 400) / span, h: 100 - Math.min(1, p.y / max) * 100 }));
  const runs: (typeof xy)[] = [];
  for (const p of xy) {
    const run = runs.at(-1);
    if (run && p.time - run.at(-1)!.time <= gap) run.push(p);
    else runs.push([p]);
  }
  const line = runs.map((r) => r.map((p, i) => (i ? "L" : "M") + p.x.toFixed(1) + " " + p.h.toFixed(2)).join("") + (r.length === 1 ? "h.1" : "")).join("");
  const area = runs.map((r) => "M" + r[0].x + " 100" + r.map((p) => "L" + p.x.toFixed(1) + " " + p.h.toFixed(2)).join("") + "L" + r.at(-1)!.x + " 100Z").join("");
  const hot = at === null ? undefined : xy.reduce<(typeof xy)[number] | undefined>((a, p) => (!a || Math.abs(p.x - at) < Math.abs(a.x - at) ? p : a), undefined);
  return (
    <figure className="chart">
      <figcaption>
        <strong>{title}</strong>
        <span>
          <b>{value}</b> <small>{sub}</small>
        </span>
      </figcaption>
      <div className="plot">
        <div className="scale" aria-hidden>
          {[1, 0.5, 0].map((g) => (
            <span key={g} style={{ top: (1 - g) * 100 + "%" }}>
              {g ? (top * g).toFixed(1) : "0"}
            </span>
          ))}
        </div>
        <div
          className="area"
          role="img"
          aria-label={title + ", " + value + ". " + sub}
          onMouseMove={(e) => {
            const r = e.currentTarget.getBoundingClientRect();
            setAt(((e.clientX - r.left) * 400) / r.width);
          }}
          onMouseLeave={() => setAt(null)}
        >
          {[0, 50, 100].map((y) => (
            <i key={y} style={{ top: y + "%" }} />
          ))}
          <svg aria-hidden viewBox="0 0 400 100" preserveAspectRatio="none">
            <path d={area} fill="var(--acc)" opacity=".07" />
            <path d={line} fill="none" stroke="var(--acc)" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" vectorEffect="non-scaling-stroke" />
          </svg>
          {hot && (
            <div className="hot" style={{ left: hot.x / 4 + "%" }}>
              <i style={{ top: hot.h + "%" }} />
              <span className={hot.x > 280 ? "left" : hot.x < 120 ? "right" : ""}>
                {mib(hot.y / 1024)}, {span > 60000 ? clock(hot.time) : Math.round((end - hot.time) / 1000) + " s ago"}
              </span>
            </div>
          )}
        </div>
      </div>
      <div className="ends">
        <span>{from}</span>
        <span>Now</span>
      </div>
    </figure>
  );
}
export const series = (points: Point[], key: "host" | "workers") => points.map((p) => ({ time: p.time, y: p[key] }));
