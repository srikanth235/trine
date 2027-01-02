//! The owner's finger on one change. A connected device has a passkey, which signs only when it has just
//! seen its owner. It signs one change and what Trine said about it. So nobody decides anything serious
//! with a device that they found or a token that they stole. The page itself is trusted: it draws what
//! the owner reads before their finger is asked for.
use crate::engine::{Engine, fail, internal};
use data_encoding::{BASE64URL, BASE64URL_NOPAD};
use ring::signature::{ECDSA_P256_SHA256_ASN1, RSA_PKCS1_2048_8192_SHA256, UnparsedPublicKey};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::ops::RangeInclusive;
use trine_core::api::{Code, Failure, Signed};

/// How a P-256 key begins in the form that browsers give it. The point itself follows.
const P256: [u8; 26] = [
    0x30, 0x59, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, 0x06, 0x08, 0x2a,
    0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07, 0x03, 0x42, 0x00,
];
const POINT_BYTES: usize = 65;
/// What kind of key it is, where it is an RSA key. Many computers with Windows make no other.
const RSA: [u8; 15] = [
    0x30, 0x0d, 0x06, 0x09, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x01, 0x05, 0x00,
];
/// 65537, the one exponent that passkeys have.
const EXPONENT: [u8; 5] = [0x02, 0x03, 0x01, 0x00, 0x01];
/// 2048 to 4096 bits. Checking a longer one only costs more.
const MODULUS_BYTES: RangeInclusive<usize> = 256..=512;
/// The kinds of parts that such a key has.
const SEQUENCE: u8 = 0x30;
const BITS: u8 = 0x03;
const NUMBER: u8 = 0x02;
/// The hash of the page's host comes first, then one byte that says what the device checked.
const FLAGS: usize = 32;
/// Someone touched it, and it was the device's owner.
const PRESENT_AND_KNOWN: u8 = 0b101;

/// The key as the browser gave it, with the one kind of signature that counts for it. `None` for a key
/// that Trine can't check.
pub(crate) fn key(passkey: &str) -> Option<UnparsedPublicKey<Vec<u8>>> {
    let key = read(passkey)?;
    if let Some(point) = key.strip_prefix(&P256) {
        let whole = point.len() == POINT_BYTES && point[0] == 4;
        return whole.then(|| UnparsedPublicKey::new(&ECDSA_P256_SHA256_ASN1, point.to_vec()));
    }
    let key = rsa(&key)?.to_vec();
    Some(UnparsedPublicKey::new(&RSA_PKCS1_2048_8192_SHA256, key))
}
/// The two numbers of an RSA key, still in their own sequence. That is how `ring` takes them.
fn rsa(key: &[u8]) -> Option<&[u8]> {
    let bits = inside(SEQUENCE, key)?.strip_prefix(&RSA)?;
    let numbers = inside(BITS, bits)?.strip_prefix(&[0])?;
    let modulus = inside(SEQUENCE, numbers)?.strip_suffix(&EXPONENT)?;
    // Its first bit is set, so a 0 before it keeps it from being negative.
    let modulus = inside(NUMBER, modulus)?.strip_prefix(&[0])?;
    let sound = MODULUS_BYTES.contains(&modulus.len())
        && modulus.first()? & 0x80 != 0
        && modulus.last()? & 1 == 1;
    sound.then_some(numbers)
}
/// What is in this part, which has to be of that kind and end where `part` ends. All parts around a modulus
/// are so long that their length takes two bytes.
fn inside(kind: u8, part: &[u8]) -> Option<&[u8]> {
    let (&[is, 0x82, high, low], inside) = part.split_first_chunk()? else {
        return None;
    };
    let length = usize::from(u16::from_be_bytes([high, low]));
    (is == kind && inside.len() == length).then_some(inside)
}
fn read(text: &str) -> Option<Vec<u8>> {
    let form = if text.ends_with('=') {
        BASE64URL
    } else {
        BASE64URL_NOPAD
    };
    form.decode(text.as_bytes()).ok()
}
/// What the page gives the passkey to sign. A change begins once, so this works once.
pub(crate) fn challenge(id: u64, digest: &str) -> String {
    BASE64URL_NOPAD.encode(&Sha256::digest(format!("Trine change {id} {digest}")))
}

/// What the browser itself says it signed.
#[derive(Deserialize)]
struct Client {
    #[serde(rename = "type")]
    kind: String,
    challenge: String,
    origin: String,
    #[serde(default, rename = "crossOrigin")]
    framed: bool,
}

/// Whether the owner agreed to this `challenge` on the page at `origin`. The passkey's own counter
/// isn't looked at: devices that share their passkeys always say 0.
fn agreed(passkey: &str, signed: &Signed, challenge: &str, (origin, host): (&str, &str)) -> bool {
    let read = || {
        let client = self::read(&signed.client)?;
        let authenticator = self::read(&signed.authenticator)?;
        let said: Client = serde_json::from_slice(&client).ok()?;
        let right = said.kind == "webauthn.get"
            && said.challenge == challenge
            && said.origin == origin
            && !said.framed
            && authenticator.get(..FLAGS)? == Sha256::digest(host).as_slice()
            && authenticator.get(FLAGS)? & PRESENT_AND_KNOWN == PRESENT_AND_KNOWN;
        let message = [&authenticator, Sha256::digest(&client).as_slice()].concat();
        let signature = self::read(&signed.signature)?;
        Some(right && key(passkey)?.verify(&message, &signature).is_ok())
    };
    read().unwrap_or(false)
}

impl Engine {
    /// Refuses unless the owner agreed to exactly this change on that device.
    pub(crate) fn verify_signed(
        &self,
        phone: &str,
        id: u64,
        digest: &str,
        signed: Option<&Signed>,
    ) -> Result<(), Failure> {
        let Some(signed) = signed else {
            return fail(
                Code::Invalid,
                "Confirm this one with your fingerprint, face or screen lock.",
            );
        };
        let passkey = self.store.passkey(phone).map_err(internal)?;
        let config = self.config();
        let page = config.phone_page_parts();
        let right = passkey
            .zip(page)
            .is_some_and(|(key, page)| agreed(&key, signed, &challenge(id, digest), page));
        if right {
            return Ok(());
        }
        eprintln!("Refused a confirmation of change {id} from {phone}: its signature is wrong.");
        fail(
            Code::Invalid,
            "Your confirmation isn't for this change as it is now. Load it again, look at it and confirm once more.",
        )
    }
}
