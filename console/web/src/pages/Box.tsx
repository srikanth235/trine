import { lookOf } from "../art";
import { MAX_CAP, RESERVE, SLOTS, bytes, clock, headroom, kib, live, mib, plural, promised, suggestedCap, totalPss } from "../model";
import { link } from "../route";
import { useConsole } from "../state";
import { AppIcon, Chart, series } from "../ui";

const DAY = 86400000;
const evenGib = (kibibytes: number) => Math.max(1, Math.ceil(kibibytes / 1048576));

export function Box() {
  const { data, points } = useConsole();
  const running = data.vms.filter(live);
  const used = data.total - data.available;
  const pss = totalPss(data.vms);
  const boot = data.vms.filter((v) => v.policy?.autostart);
  const plan = promised(data);
  const free = headroom(data);
  const history = data.history;
  const highest = (key: "host" | "workers") => Math.max(0, ...history.map((p) => p[key] ?? 0));
  const from = history.length ? clock(history.at(-1)!.time - DAY) + " yesterday" : "24 hours ago";
  const host = evenGib(data.total);
  const guests = evenGib(Math.max(pss ?? 0, highest("workers"), ...points.map((p) => p.workers ?? 0)) * 1.1);
  const zolas = Math.max(0, Math.min(SLOTS - data.vms.length, Math.floor(free / 192)));
  return (
    <>
      <section className="title">
        <div>
          <h1>Whitefield</h1>
          <p>
            Raspberry Pi 4, ARM64, libkrun.{data.temp !== null && " " + (data.temp / 1000).toFixed(1) + " °C."} {data.vms.length} of {SLOTS} slots used.
          </p>
        </div>
      </section>
      <section className="charts" aria-label="Last 60 seconds">
        <Chart title="Pi memory" value={kib(used)} sub={Math.round((used / data.total) * 100) + "% of " + kib(data.total) + ", " + kib(data.available) + " available"} points={series(points, "host")} span={60000} gap={6000} top={host} from="60 seconds ago" />
        <Chart title="microVM memory, PSS" value={kib(pss)} sub={mib(running.reduce((n, v) => n + v.assigned, 0)) + " assigned to running VMs"} points={series(points, "workers")} span={60000} gap={6000} top={guests} from="60 seconds ago" />
      </section>
      <section>
        <h2>Capacity</h2>
        <p>
          <span className="figure">{mib(free)}</span> left to allocate.{" "}
          <span className="mute">
            {mib(plan)} of {mib(data.budget)} is promised to apps that start at boot.
          </span>
        </p>
        <div className="budget" role="img" aria-label={mib(plan) + " promised of " + mib(data.budget)}>
          {boot.map((v) => (
            <i key={v.id} style={{ width: (v.policy!.limit_mib * 100) / data.budget + "%", background: lookOf(v.app, v.id).bar }} />
          ))}
        </div>
        <div className="legend">
          {boot.map((v) => (
            <span key={v.id}>
              <i style={{ background: lookOf(v.app, v.id).bar }} />
              {v.name} <small>{mib(v.policy!.limit_mib)}</small>
            </span>
          ))}
        </div>
        <p className="mute">
          Trine keeps {RESERVE} MiB available for the Pi when it starts an app. Stopping an idle app frees its memory. {zolas ? "There’s room for " + plural(zolas, "more Zola site") + " at boot." : "There’s no room for another Zola site at boot."}
        </p>
      </section>
      <section>
        <h2>Memory limits</h2>
        {!running.length && <p className="mute">Start an app to see its memory limit.</p>}
        {running.length > 0 && (
          <div className="table-box">
            <table className="limits">
              <thead>
                <tr>
                  <th scope="col">microVM</th>
                  <th scope="col">PID</th>
                  <th scope="col">PSS</th>
                  <th scope="col">Charged to its cgroup</th>
                  <th scope="col">Peak</th>
                  <th scope="col">Swap</th>
                  <th scope="col">Suggested cap</th>
                </tr>
              </thead>
              <tbody>
                {running.map((v) => {
                  const g = v.cgroup;
                  const limit = Number(g?.max);
                  const capped = Number.isFinite(limit) && limit > 0;
                  const share = g && capped ? Math.min(100, Math.round((g.current * 100) / limit)) : 0;
                  const suggested = suggestedCap(v);
                  const raise = !!suggested && !!v.policy && suggested > v.policy.limit_mib;
                  return (
                    <tr key={v.id}>
                      <th scope="row">
                        <a className="identity" href={link("apps", v.id)}>
                          <AppIcon app={v.app} id={v.id} size={36} />
                          <span>
                            <strong>{v.name}</strong>
                            <small>{mib(v.assigned)} guest RAM</small>
                          </span>
                        </a>
                      </th>
                      <td>{v.pid}</td>
                      <td>{kib(v.pss)}</td>
                      <td>
                        {!g ? (
                          <span className="mute">No reading</span>
                        ) : (
                          <>
                            {bytes(g.current)} {capped ? "of " + bytes(limit) : ", no limit"}
                            {capped && <Meter share={share} label={v.name + " memory against its cap"} />}
                          </>
                        )}
                      </td>
                      <td>{bytes(g?.peak ?? null)}</td>
                      <td>{swap(g?.swapMax)}</td>
                      <td>
                        {!v.policy ? (
                          <span className="mute">Set by hand</span>
                        ) : suggested ? (
                          <a className={"btn link" + (raise ? " warn" : "")} href={link("apps", v.id, "settings")} aria-label={"Edit the memory cap for " + v.name}>
                            {raise ? "Raise to " + mib(Math.min(suggested, MAX_CAP)) : "Fine, " + mib(suggested)}
                          </a>
                        ) : (
                          "–"
                        )}
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        )}
        <p className="mute">Suggestions add 25% to the peak, rounded up to 32 MiB. You decide whether to change a cap.</p>
      </section>
      <section>
        <h2>Last 24 hours</h2>
        <div className="charts">
          <Chart title="Pi memory" value={kib(highest("host"))} sub="highest" points={series(history, "host")} span={DAY} gap={1200000} top={host} from={from} />
          <Chart title="All microVMs, PSS" value={kib(highest("workers"))} sub="highest" points={series(history, "workers")} span={DAY} gap={1200000} top={guests} from={from} />
        </div>
        <p className="mute">Highest sample in each 10 minutes. {history.length} of 144 intervals recorded.</p>
      </section>
      <details>
        <summary>How to read these numbers</summary>
        <p>Pi memory is total RAM minus what Linux reports as available, so it already includes the workers. PSS counts a worker’s private pages plus its share of shared pages. Some kernel costs fall outside it.</p>
        <p>Assigned memory is guest RAM. Linux charges the VM’s cgroup for the worker, guest, file cache and kernel allocations, and the cap applies to that charge. A worker can be stopped if Linux can’t reclaim enough. Peak covers the current cgroup lifetime.</p>
        <p>Samples arrive every 2 seconds while this page is visible. Gaps are missing samples.</p>
      </details>
    </>
  );
}
export const Meter = ({ share, label }: { share: number; label: string }) => (
  <div className={"meter" + (share >= 85 ? " high" : "")} role="meter" aria-label={label} aria-valuenow={share} aria-valuemin={0} aria-valuemax={100}>
    <i style={{ width: share + "%" }} />
  </div>
);
export const swap = (max: string | null | undefined) => (max == null ? "Unknown" : max === "0" ? "Off" : max === "max" ? "No limit" : bytes(Number(max)));
