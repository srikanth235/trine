//! The owner's finger on one change. A paired phone has a passkey, which signs only when it has just
//! seen its owner. It signs one change and what Trine said about it. So nobody decides anything serious
//! with a phone that they found or a token that they stole. The page itself is trusted: it draws what
//! the owner reads before their finger is asked for.
use crate::engine::{Engine, fail, internal};
use data_encoding::{BASE64URL, BASE64URL_NOPAD};
use ring::signature::{ECDSA_P256_SHA256_ASN1, UnparsedPublicKey};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use trine_core::api::{Code, Failure, Signed};

/// How a P-256 key begins in the form that browsers give it. The point itself follows.
const P256: [u8; 26] = [
    0x30, 0x59, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, 0x06, 0x08, 0x2a,
    0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07, 0x03, 0x42, 0x00,
];
const POINT_BYTES: usize = 65;
/// The hash of the page's host comes first, then one byte that says what the phone checked.
const FLAGS: usize = 32;
/// Someone touched it, and it was the phone's owner.
const PRESENT_AND_KNOWN: u8 = 0b101;

/// `None` for a key that Trine can't check.
pub(crate) fn point(passkey: &str) -> Option<Vec<u8>> {
    let point = read(passkey)?.strip_prefix(&P256)?.to_vec();
    (point.len() == POINT_BYTES && point[0] == 4).then_some(point)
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
/// isn't looked at: phones that share their passkeys always say 0.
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
        let key = UnparsedPublicKey::new(&ECDSA_P256_SHA256_ASN1, point(passkey)?);
        let signature = self::read(&signed.signature)?;
        Some(right && key.verify(&message, &signature).is_ok())
    };
    read().unwrap_or(false)
}

impl Engine {
    /// Refuses unless the owner agreed to exactly this change on that phone.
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
                "Confirm this one with your fingerprint or face.",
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
            "Your phone's confirmation isn't for this change as it is now. Load it again, look at it and confirm once more.",
        )
    }
}
