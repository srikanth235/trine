import { randomBytes, createCipheriv, createDecipheriv } from "node:crypto";
import {
  mkdirSync,
  readFileSync,
  writeFileSync,
  statSync,
  existsSync,
  renameSync,
} from "node:fs";
import { homedir } from "node:os";
import { join, resolve } from "node:path";
import { execFileSync } from "node:child_process";
import { strict as assert } from "node:assert";
process.umask(0o077);
const ssh = [
  "-o",
  "BatchMode=yes",
  "-o",
  "ForwardAgent=no",
  "-o",
  "StrictHostKeyChecking=yes",
  "pi@raspberrypi4.local",
];
const root = join(homedir(), "Library/Application Support/Trine");
const keyPath = join(homedir(), ".config/trine/recovery.key");
const action = process.argv[2] ?? "backup";
const dir =
  action === "backup"
    ? join(root, "Backups", new Date().toISOString().replaceAll(":", "-"))
    : resolve(process.argv[3]);
const slots = [1, 2, 3, 4];
function invoke(op, id, tag = "", input) {
  return execFileSync(
    "ssh",
    [
      ...ssh,
      "sudo -n /opt/trine/trine-admin " +
        op +
        " " +
        id +
        " " +
        tag,
    ],
    {
      input,
      timeout: 300000,
      maxBuffer: 1100 * 1024 * 1024,
      stdio: ["pipe", "pipe", "inherit"],
    },
  );
}
if (action === "backup") {
  mkdirSync(dir, { recursive: true, mode: 0o700 });
  mkdirSync(join(homedir(), ".config/trine"), { recursive: true, mode: 0o700 });
  if (!existsSync(keyPath))
    writeFileSync(keyPath, randomBytes(32), { mode: 0o600, flag: "wx" });
}
const key = readFileSync(keyPath);
assert.equal(key.length, 32);
assert.equal(statSync(keyPath).mode & 0o077, 0);
const aad = (id) => Buffer.from("Trine private disk v1 / " + id);
function seal(buf, id) {
  const iv = randomBytes(12);
  const enc = createCipheriv("aes-256-gcm", key, iv);
  enc.setAAD(aad(id));
  return Buffer.concat([iv, enc.update(buf), enc.final(), enc.getAuthTag()]);
}
function open(buf, id) {
  const dec = createDecipheriv("aes-256-gcm", key, buf.subarray(0, 12));
  dec.setAAD(aad(id));
  dec.setAuthTag(buf.subarray(-16));
  return Buffer.concat([dec.update(buf.subarray(12, -16)), dec.final()]);
}
console.log(dir);
for (const id of slots) {
  const file = join(dir, "vm-" + id + ".trine");
  if (action === "backup") {
    const disk = invoke("snapshot", id);
    assert(disk.length > 100);
    const boxed = seal(disk, id);
    writeFileSync(file + ".part", boxed, { flag: "wx", mode: 0o600 });
    assert(open(readFileSync(file + ".part"), id).equals(disk));
    renameSync(file + ".part", file);
    console.log("Verified encrypted VM", id, boxed.length, "bytes");
  } else if (action === "restore" || action === "finish") {
    const tag = process.argv[4];
    assert(/^[a-f0-9]{24}$/.test(tag));
    const disk =
      action === "restore" ? open(readFileSync(file), id) : undefined;
    console.log(invoke(action, id, tag, disk).toString().trim());
  } else throw Error("Select backup, restore or finish");
}
if (action === "backup")
  writeFileSync(
    join(dir, "COMPLETE"),
    "Trine v1 / four private guest disks\n",
    { flag: "wx", mode: 0o600 },
  );
