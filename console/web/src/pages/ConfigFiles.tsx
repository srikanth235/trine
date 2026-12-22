import { useState } from "react";
import { AuthError, type VM } from "../api";
import { RemoveFileDialog, restartNote } from "../dialogs";
import { live } from "../model";
import { useConsole, useSettings } from "../state";
import { Button, Field, Input, Problem } from "../ui";

const main = "opencode.json";
const NEW = "";
const example = JSON.stringify({ share: "disabled", snapshots: true }, null, 2);

export function ConfigFiles({ vm }: { vm: VM }) {
  const { data, blocked: busy, submit, show } = useConsole();
  const { saved, current, error: loadError, retry } = useSettings();
  const blocked = busy || !current;
  const [path, setPath] = useState(main);
  /** Unsaved text for each file, so switching files loses nothing. */
  const [drafts, setDrafts] = useState<Record<string, string>>({});
  const [command, setCommand] = useState("");
  const [error, setError] = useState("");
  const [sending, setSending] = useState(false);
  if (!saved)
    return loadError ? (
      <div className="line">
        <Problem>{loadError}</Problem>
        <Button onClick={retry}>Try again</Button>
      </div>
    ) : (
      <p role="status">Loading files…</p>
    );
  const stored = saved.files[path] ?? "";
  const body = drafts[path] ?? stored;
  const changed = body !== stored || (path === NEW && !!command);
  const size = new TextEncoder().encode(body).length;
  const drop = (p: string) => setDrafts(({ [p]: _, ...rest }) => rest);
  const files = [main, ...Object.keys(saved.files).filter((p) => p !== main)];
  const save = async () => {
    setError("");
    let file = path;
    if (path === NEW) {
      if (!/^[a-zA-Z0-9][a-zA-Z0-9_-]{0,47}$/.test(command)) return setError("Start with a letter or number. Use up to 48 letters, digits, dashes or underscores.");
      if (["init", "goal", "review", "automation"].includes(command.toLowerCase())) return setError("That command is built into OpenCode. Choose another name.");
      file = "commands/" + command + ".md";
      if (saved.files[file]) return setError("That command exists. Pick its file to edit it.");
    }
    if (file === main) {
      try {
        JSON.parse(body);
      } catch {
        return setError("Check the JSON. Remove comments and trailing commas.");
      }
    }
    if (size > 16384) return setError("Files can be up to 16 KiB.");
    setSending(true);
    try {
      await submit("Saving " + file, { kind: "settings", revision: saved.revision, edit: { op: "save_file", path: file, body } }, vm.id);
      if (path === NEW) {
        // Keep the text as a draft of the new file until the job has written it.
        setDrafts(({ [NEW]: text, ...rest }) => ({ ...rest, [file]: text }));
        setCommand("");
        setPath(file);
      }
    } catch (e) {
      if (!(e instanceof AuthError)) setError((e as Error).message);
    } finally {
      setSending(false);
    }
  };
  const pick = (p: string) => {
    setPath(p);
    setError("");
  };
  const listed = path && !files.includes(path) ? [...files, path] : files;
  return (
    <div className="two files">
      <section>
        <div className="file-list">
          {listed.map((p) => (
            <button key={p} type="button" aria-pressed={p === path} onClick={() => pick(p)}>
              {p}
              {!saved.files[p] && <small> new</small>}
              {drafts[p] !== undefined && drafts[p] !== (saved.files[p] ?? "") && <small> edited</small>}
            </button>
          ))}
          <button type="button" aria-pressed={path === NEW} onClick={() => pick(NEW)}>
            New command
          </button>
        </div>
        <p className="mute">Saved under /etc/opencode. The workspace stays separate. Files here are readable, so keep credentials in shared secrets.</p>
      </section>
      <form
        className="stack tight"
        onSubmit={(e) => {
          e.preventDefault();
          void save();
        }}
      >
        {path === NEW && (
          <Field label="Command name">
            <Input maxLength={48} placeholder="check-tests" value={command} onChange={(e) => setCommand(e.target.value)} />
          </Field>
        )}
        <Field label="File contents" hint={size.toLocaleString() + " of 16,384 bytes"}>
          <textarea
            aria-label="File contents"
            rows={14}
            spellCheck={false}
            autoComplete="off"
            placeholder={path === main ? example : "Describe the task for this command. Use $ARGUMENTS for input."}
            value={body}
            onChange={(e) => {
              setDrafts({ ...drafts, [path]: e.target.value });
              setError("");
            }}
          />
        </Field>
        {path === main ? (
          <details>
            <summary>Supported settings</summary>
            <p>model (provider/model), default_agent, username, timezone, snapshots, automations, share (disabled or manual), update (disable), compaction (auto, background or prune) and $schema. Strict JSON, no comments.</p>
          </details>
        ) : (
          <p className="mute">
            Use <code>/{path ? path.slice(9, -3) : command || "check-tests"}</code> in OpenCode after the restart. Reopen the workspace if its menu is stale.
          </p>
        )}
        <Problem>{error}</Problem>
        <div className="actions">
          <Button type="submit" kind="primary" disabled={blocked || sending || !changed || !body.trim()}>
            {live(vm) ? "Save and restart" : "Save file"}
          </Button>
          {path === main && !body && <Button onClick={() => setDrafts({ ...drafts, [main]: example })}>Use example</Button>}
          {changed && (
            <Button
              onClick={() => {
                drop(path);
                setCommand("");
                setError("");
                if (!files.includes(path)) setPath(main);
              }}
            >
              Discard edits
            </Button>
          )}
          {saved.files[path] !== undefined && (
            <Button
              kind="danger"
              disabled={blocked || changed}
              onClick={() =>
                show(
                  <RemoveFileDialog
                    path={path}
                    vm={vm}
                    revision={saved.revision}
                    done={() => {
                      drop(path);
                      setPath(main);
                    }}
                  />,
                )
              }
            >
              Remove file
            </Button>
          )}
        </div>
        {changed && <p className="mute">{restartNote(data.vms, [vm.id])}</p>}
      </form>
    </div>
  );
}
