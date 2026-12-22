import { useEffect, useState } from "react";
import { AuthError, api, type VM } from "../api";
import { link } from "../route";
import { useConsole, useSettings } from "../state";
import { Button, Chips, Field, Input, Problem } from "../ui";

const modes = ["One value", "Multiline", "Paste .env"] as const;
export function parseEnv(text: string) {
  const vars = new Map<string, string>();
  for (const [i, row] of text.split(/\r?\n/).entries()) {
    const line = row.trim();
    if (!line || line.startsWith("#")) continue;
    const match = /^([A-Za-z_][A-Za-z0-9_]*)\s*=\s*(.*)$/.exec(line);
    if (!match) throw Error("Use NAME=value on line " + (i + 1) + ".");
    const [, key, raw] = match;
    if (vars.has(key)) throw Error("Duplicate name on line " + (i + 1) + ".");
    const quoted = raw.startsWith('"') || raw.startsWith("'");
    if (quoted && (raw.length < 2 || !raw.endsWith(raw[0]))) throw Error("Close the quote on line " + (i + 1) + ".");
    vars.set(key, quoted ? raw.slice(1, -1) : raw);
  }
  return Object.fromEntries(vars);
}

export function Environment({ vm }: { vm: VM }) {
  const { data, blocked, submit } = useConsole();
  const { saved } = useSettings();
  const [keys, setKeys] = useState<string[] | null>(null);
  const [mode, setMode] = useState<(typeof modes)[number]>("One value");
  const [name, setName] = useState("");
  const [value, setValue] = useState("");
  const [removed, setRemoved] = useState<string[]>([]);
  const [error, setError] = useState("");
  const [sending, setSending] = useState(false);
  const version = data.working ? "working" : (data.task?.phase ?? "") + (data.task?.at ?? "");
  useEffect(() => {
    if (version === "working") return;
    let current = true;
    api<{ names: string[] }>("vms/" + vm.id + "/environment").then(
      (r) => {
        if (!current) return;
        setKeys(r.names);
        setRemoved((old) => old.filter((k) => r.names.includes(k)));
      },
      () => current && setError("Couldn’t load the saved names."),
    );
    return () => {
      current = false;
    };
  }, [vm.id, version]);
  const save = async () => {
    setError("");
    try {
      const set = mode === "Paste .env" ? parseEnv(value) : name ? { [name]: value } : {};
      const names = Object.keys(set);
      if (!names.length && !removed.length) throw Error("Enter a variable, or mark a saved one for removal.");
      const wrong = names.find((k) => !/^[_A-Za-z][_A-Za-z0-9]{0,95}$/.test(k));
      if (wrong) throw Error(wrong + " isn’t a valid name.");
      if (names.some((k) => removed.includes(k))) throw Error("Undo the removal before you replace a value.");
      if (new Set([...keys!, ...names]).size - removed.length > 48) throw Error("An app can have up to 48 variables.");
      if (Object.values(set).some((v) => v.includes("\0") || new TextEncoder().encode(v).length > 8192)) throw Error("Values can be up to 8 KiB.");
      setSending(true);
      await submit("Saving variables for " + vm.name, { kind: "environment", id: vm.id, set, remove: removed }, vm.id);
      setName("");
      setValue("");
    } catch (e) {
      if (e instanceof AuthError) return;
      const message = (e as Error).message;
      setError(message === "Invalid maintenance request." ? "The Pi refused this. Check for a reserved name, or more than 32 KiB in one go." : message);
    } finally {
      setSending(false);
    }
  };
  const grants = (saved?.secrets ?? []).filter((s) => s.grants[vm.id]);
  return (
    <div className="two">
      <section>
        <h3>Saved variables</h3>
        <p className="mute">Only this app receives them. Values stay hidden once saved.</p>
        {keys === null && !error && <p role="status">Loading names…</p>}
        <div>
          {keys?.map((k) => {
            const gone = removed.includes(k);
            return (
              <div key={k} className="line">
                <code className={gone ? "struck" : ""}>{k}</code>
                {!gone && (
                  <Button
                    kind="link"
                    aria-label={"Replace " + k}
                    onClick={() => {
                      setMode("One value");
                      setName(k);
                      setValue("");
                    }}
                  >
                    Replace
                  </Button>
                )}
                <Button kind="link" className={gone ? "" : "bad"} aria-label={(gone ? "Keep " : "Remove ") + k} onClick={() => setRemoved(gone ? removed.filter((x) => x !== k) : [...removed, k])}>
                  {gone ? "Undo" : "Remove"}
                </Button>
              </div>
            );
          })}
        </div>
        {keys?.length === 0 && <p>No custom variables.</p>}
        {grants.length > 0 && (
          <>
            <h3>From shared secrets</h3>
            <div>
              {grants.map((s) => (
                <div key={s.name} className="line">
                  <code>{s.grants[vm.id]}</code>
                  <a className="btn link" href={link("access")}>
                    {s.name}
                  </a>
                </div>
              ))}
            </div>
          </>
        )}
      </section>
      <section>
        <h3>Add or replace</h3>
        <form
          className="stack tight"
          autoComplete="off"
          onSubmit={(e) => {
            e.preventDefault();
            void save();
          }}
        >
          <Chips
            label="Input format"
            options={modes}
            value={mode}
            pick={(m) => {
              setMode(m);
              setValue("");
              setError("");
            }}
          />
          {mode !== "Paste .env" && (
            <Field label="Name">
              <Input maxLength={96} placeholder={vm.app === "OpenCode" ? "ANTHROPIC_API_KEY" : "LOG_LEVEL"} value={name} onChange={(e) => setName(e.target.value)} />
            </Field>
          )}
          {mode === "One value" ? (
            <Field label="Value">
              <Input type="password" autoComplete="new-password" value={value} onChange={(e) => setValue(e.target.value)} />
            </Field>
          ) : (
            <Field label={mode === "Multiline" ? "Multiline value" : "NAME=value, one per line"}>
              <textarea rows={6} spellCheck={false} autoComplete="off" value={value} onChange={(e) => setValue(e.target.value)} />
            </Field>
          )}
          <p className="mute">
            {mode === "Paste .env" && "Comments and blank lines are skipped. Saved variables you leave out stay as they are. "}
            Values are literal. Login, connection and system names are reserved.
            {vm.app === "OpenCode" && " Code running in this app can read provider keys, so use a dedicated key."}
          </p>
          <Problem>{error}</Problem>
          <div>
            <Button type="submit" kind="primary" disabled={blocked || sending || !keys}>
              {vm.healthy ? "Save and restart" : "Save"}
            </Button>
          </div>
        </form>
      </section>
    </div>
  );
}
