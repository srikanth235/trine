// What this device keeps, and the lock on it. The lock is a passkey. The device makes it, never shows it and
// only uses it when it has just seen its owner. It gives a secret that it alone can give again (PRF),
// which opens what is kept here. It also signs what the owner approves.
import { forgetApps } from "./kept";
import type { Signed } from "../api";

export type Kept = {
  /** This device's token, and which server it is for. */
  key: string;
  /** The relay that the server was last at. */
  relay: string | null;
  signedIn: boolean;
  /** This is the device of someone in the household. It has their apps, and no password opens more. */
  family?: boolean;
};
/** As it is stored. Only what is sealed would be of use to anyone else. */
type Lock = { credential: string; salt: string; passkey: string };
type Stored = Lock & { own?: string; sealed?: { iv: string; data: string } };

const place = "trine-lock";
const stored = (): Stored | null => JSON.parse(localStorage.getItem(place) ?? "null");
const store = (now: Stored) => localStorage.setItem(place, JSON.stringify(now));

let kept: Kept | null = null;
let lock: (Lock & { key: CryptoKey }) | null = null;

/** `new`: no server yet. `locked`: there is one, and the owner's finger opens the way to it. */
export const standing = (): "new" | "locked" | "open" => (kept ? "open" : stored()?.sealed ? "locked" : "new");
export const held = () => kept;
export const passkey = () => lock!.passkey;
/** The owner's own relay, which the page may already call while it is locked. */
export const ownRelay = () => stored()?.own ?? null;

/** Nothing stays, not the passkey either: what it opened and signed for is over. */
export function forget() {
  const gone = stored()?.credential;
  localStorage.removeItem(place);
  kept = lock = null;
  void forgetApps().catch(() => {});
  type Tidy = { signalUnknownCredential?: (which: { rpId: string; credentialId: string }) => Promise<void> };
  if (gone) void (PublicKeyCredential as Tidy).signalUnknownCredential?.({ rpId: location.hostname, credentialId: gone }).catch(() => {});
}

/** An earlier try may have made a passkey that the owner has deleted since. Then the next try makes another. */
export const startOver = () => {
  if (!lock) forget();
};

const letters = (bytes: ArrayBuffer) =>
  btoa(String.fromCharCode(...new Uint8Array(bytes)))
    .replace(/\+/g, "-")
    .replace(/\//g, "_")
    .replace(/=+$/, "");
const bytes = (text: string) => Uint8Array.from(atob(text.replace(/-/g, "+").replace(/_/g, "/")), (c) => c.charCodeAt(0));
const random = (n: number) => crypto.getRandomValues(new Uint8Array(n));
const utf8 = (text: string) => new TextEncoder().encode(text);

/** This browser can't do what the lock needs. */
export class CantLock extends Error {}
/** Whether it is worth asking. Some browsers only know once they have tried. */
export async function canLock() {
  try {
    if (!(await PublicKeyCredential.isUserVerifyingPlatformAuthenticatorAvailable())) return false;
    const can: Record<string, boolean | undefined> = (await PublicKeyCredential.getClientCapabilities?.()) ?? {};
    return can["extension:prf"] !== false;
  } catch {
    return false;
  }
}

// A browser shows its sheet only straight from the owner's tap. So nothing here waits before it asks.
async function finger({ credential, salt }: Lock, challenge: BufferSource) {
  const got = await navigator.credentials.get({
    publicKey: {
      challenge,
      allowCredentials: [{ type: "public-key", id: bytes(credential) }],
      userVerification: "required",
      extensions: { prf: { eval: { first: bytes(salt) } } },
    },
  });
  return got as PublicKeyCredential;
}
const secretOf = (from: PublicKeyCredential) => from.getClientExtensionResults().prf?.results?.first;
async function keyFrom(secret: BufferSource | undefined) {
  if (!secret) throw new CantLock();
  const raw = await crypto.subtle.importKey("raw", secret, "HKDF", false, ["deriveKey"]);
  const how = { name: "HKDF", hash: "SHA-256", salt: new Uint8Array(), info: utf8("trine phone 1") };
  return crypto.subtle.deriveKey(how, raw, { name: "AES-GCM", length: 256 }, false, ["encrypt", "decrypt"]);
}

/** Makes the passkey, or asks for the one that an earlier try made. */
export async function makeLock() {
  if (lock) return;
  const had = stored();
  if (had) {
    lock = { ...had, key: await keyFrom(secretOf(await finger(had, random(32)))) };
    return;
  }
  const salt = random(32);
  const made = (await navigator.credentials.create({
    publicKey: {
      challenge: random(32),
      rp: { name: "Trine" },
      user: { id: random(16), name: "Trine", displayName: "Your Trine server" },
      // The two kinds that Trine knows, ES256 and RS256. Many computers with Windows only make the second.
      pubKeyCredParams: [-7, -257].map((alg) => ({ type: "public-key", alg })),
      authenticatorSelection: { authenticatorAttachment: "platform", residentKey: "required", userVerification: "required" },
      extensions: { prf: { eval: { first: salt } } },
    },
  })) as PublicKeyCredential;
  const passkey = (made.response as AuthenticatorAttestationResponse).getPublicKey();
  const { prf } = made.getClientExtensionResults();
  if (!passkey || !(prf?.enabled || prf?.results)) throw new CantLock();
  const fresh = { credential: letters(made.rawId), salt: letters(salt.buffer), passkey: letters(passkey) };
  // From here on a second try uses this one. Not every device gives the secret at once.
  store(fresh);
  lock = { ...fresh, key: await keyFrom(secretOf(made) ?? secretOf(await finger(fresh, random(32)))) };
}
export async function unlock() {
  const had = stored();
  if (!had?.sealed) return;
  const key = await keyFrom(secretOf(await finger(had, random(32))));
  const open = await crypto.subtle.decrypt({ name: "AES-GCM", iv: bytes(had.sealed.iv) }, key, bytes(had.sealed.data));
  kept = JSON.parse(new TextDecoder().decode(open));
  lock = { ...had, key };
}

let sealing = Promise.resolve();
/** Seals what is new without asking for the finger again. */
export function keep(news: Partial<Kept>): Promise<void> {
  kept = { key: "", relay: null, signedIn: false, ...kept, ...news };
  return (sealing = sealing.then(async () => {
    // Another tab may have forgotten the server by now.
    if (!kept || !lock || stored()?.credential !== lock.credential) return;
    const { key, ...open } = lock;
    const own = kept.key.split("@")[1];
    const iv = random(12);
    const data = await crypto.subtle.encrypt({ name: "AES-GCM", iv }, key, utf8(JSON.stringify(kept)));
    store({ ...open, own, sealed: { iv: letters(iv.buffer), data: letters(data) } });
  }));
}

/** Gets ready to have the owner agree to one change as Trine described it. */
export async function signer(id: number, digest: string): Promise<() => Promise<Signed>> {
  const challenge = await crypto.subtle.digest("SHA-256", utf8(`Trine change ${id} ${digest}`));
  return async () => {
    const { response } = await finger(lock!, challenge);
    const { clientDataJSON, authenticatorData, signature } = response as AuthenticatorAssertionResponse;
    return { client: letters(clientDataJSON), authenticator: letters(authenticatorData), signature: letters(signature) };
  };
}
