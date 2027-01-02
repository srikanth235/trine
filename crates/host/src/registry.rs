//! Downloads from container registries, without an account. Everything is checked against the digest
//! that named it.
use crate::{outbound::public, trust::tls};
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{self, Read, Write},
    path::Path,
    time::Duration,
};
use trine_core::{host::Result, manifest::Image};
use ureq::{
    Agent, Body,
    config::Config,
    http::{Response, StatusCode, Uri, header},
    unversioned::{
        resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver},
        transport::{DefaultConnector, NextTimeout},
    },
};

const DOCKER: &str = "docker.io";
/// Manifests and settings are small. This is far more than any real one.
const LARGEST_TEXT: u64 = 8 << 20;
const LARGEST_LAYER: u64 = 32 << 30;
const ATTEMPTS: u32 = 3;
/// What images call this kind of computer.
const MACHINE: &str = if cfg!(target_arch = "aarch64") {
    "arm64"
} else {
    "amd64"
};
const KINDS: &str = "application/vnd.oci.image.index.v1+json, \
    application/vnd.docker.distribution.manifest.list.v2+json, \
    application/vnd.oci.image.manifest.v1+json, \
    application/vnd.docker.distribution.manifest.v2+json";

#[derive(Deserialize, Debug, Clone)]
pub struct Piece {
    pub digest: String,
    pub size: u64,
}
#[derive(Deserialize)]
pub struct Contents {
    pub config: Piece,
    pub layers: Vec<Piece>,
}
/// One image at its registry.
pub struct Source {
    agent: Agent,
    architecture: &'static str,
    name: String,
    registry: String,
    /// `https://host/v2/repository`.
    base: String,
    token: Option<String>,
}
/// Agents choose registries, and a registry can send us on, so each address is checked like those
/// that apps connect to. Only a proxy that root has set may be private; it then looks up names.
#[derive(Debug)]
struct PublicOnly(DefaultResolver);
const PRIVATE: &str = "it has no public address";
impl Resolver for PublicOnly {
    fn resolve(
        &self,
        uri: &Uri,
        config: &Config,
        timeout: NextTimeout,
    ) -> std::result::Result<ResolvedSocketAddrs, ureq::Error> {
        let found = self.0.resolve(uri, config, timeout)?;
        if config.proxy().is_some_and(|p| Some(p.host()) == uri.host()) {
            return Ok(found);
        }
        let mut public_ones = self.empty();
        for address in found.iter().filter(|a| public(a.ip())) {
            public_ones.push(*address);
        }
        if public_ones.is_empty() {
            return Err(io::Error::other(PRIVATE).into());
        }
        Ok(public_ones)
    }
}
fn agent(patience: Option<Duration>) -> Agent {
    // The proxy settings in the environment apply by themselves.
    let config = Agent::config_builder()
        .tls_config(tls())
        .https_only(true)
        .http_status_as_error(false)
        .user_agent("trine")
        .timeout_global(patience)
        .timeout_connect(Some(Duration::from_secs(20)))
        .timeout_recv_response(Some(Duration::from_secs(60)))
        .timeout_per_read(Some(Duration::from_secs(60)))
        .build();
    Agent::with_parts(
        config,
        DefaultConnector::default(),
        PublicOnly(DefaultResolver::default()),
    )
}
/// The hexadecimal part, when it is a digest we can check. It becomes part of file names.
pub fn hex(digest: &str) -> Result<&str> {
    digest
        .strip_prefix("sha256:")
        .filter(|h| {
            h.len() == 64
                && h.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        })
        .ok_or_else(|| {
            format!(
                "\"{}\" isn't a digest Trine can check.",
                digest.escape_debug()
            )
        })
}
pub fn digest(bytes: &[u8]) -> String {
    name_of(Sha256::digest(bytes).as_slice())
}
fn name_of(hash: &[u8]) -> String {
    let hex: String = hash.iter().map(|b| format!("{b:02x}")).collect();
    format!("sha256:{hex}")
}
/// `Bearer realm="…",service="…",scope="…"`.
fn challenge(header: &str) -> Option<(String, Vec<(String, String)>)> {
    let (kind, mut rest) = header.split_once(' ')?;
    if !kind.eq_ignore_ascii_case("bearer") {
        return None;
    }
    let mut realm = None;
    let mut query = vec![];
    while let Some((key, after)) = rest.split_once("=\"") {
        let (value, after) = after.split_once('"')?;
        match key.trim_matches([',', ' ']) {
            "realm" => realm = Some(value.to_string()),
            key @ ("service" | "scope") => query.push((key.into(), value.into())),
            _ => {}
        }
        rest = after;
    }
    Some((realm.filter(|r| r.starts_with("https://"))?, query))
}
/// The large registries that anyone can put an image on.
pub(crate) fn is_known(registry: &str) -> bool {
    matches!(
        registry,
        DOCKER | "ghcr.io" | "quay.io" | "registry.gitlab.com"
    )
}
/// The agent can be on a different CPU from the server. Read only public
/// metadata, without downloading layers, exposing image settings or writing to disk.
pub fn check_image(text: &str, architecture: &str) -> Result<String> {
    if text.contains('@') {
        return Err("Supply a tag without a digest.".into());
    }
    inspect_image(text, architecture).map(|(platform, _)| platform)
}
/// The platform digest is for deployment. The index digest, when present,
/// is the publisher's multi-platform artifact to check for signatures.
pub fn inspect_image(text: &str, architecture: &str) -> Result<(String, String)> {
    let image = Image::parse(text).ok_or("Supply registry/repository:tag.")?;
    // This runs on the agent's computer. Never let a project pick an arbitrary
    // HTTPS endpoint there. The server's normal image pull policy is unchanged.
    if !is_known(&image.registry) {
        return Err("Check this registry's official metadata separately. This lookup supports Docker Hub, GHCR, Quay and GitLab.com.".into());
    }
    if matches!(image.tag.as_str(), "." | "..") {
        return Err(
            "Check a tag without a digest. Compare the result with the expected digest.".into(),
        );
    }
    let mut source = Source::new(&image);
    source.architecture = match architecture {
        "aarch64" => "arm64",
        "x86_64" => "amd64",
        _ => return Err("Unknown server architecture.".into()),
    };
    let (digest, manifest, index) =
        source.resolve(image.digest.as_deref().unwrap_or(&image.tag))?;
    let settings = source.settings(&manifest.config)?;
    if settings["os"] != "linux" || settings["architecture"] != source.architecture {
        return Err(source.not_for_us());
    }
    Ok((digest, index))
}

impl Source {
    pub fn new(image: &Image) -> Self {
        let (host, repository) = match image.registry.as_str() {
            // Docker's own images are in a folder that people leave out.
            DOCKER if !image.repository.contains('/') => (
                "registry-1.docker.io",
                format!("library/{}", image.repository),
            ),
            DOCKER => ("registry-1.docker.io", image.repository.clone()),
            other => (other, image.repository.clone()),
        };
        Self {
            agent: agent(None),
            architecture: MACHINE,
            name: format!("{}:{}", image.source(), image.tag),
            registry: image.registry.clone(),
            base: format!("https://{host}/v2/{repository}"),
            token: None,
        }
    }
    /// For a look at what it says. Each answer has to be complete by then.
    pub fn within(image: &Image, patience: Duration) -> Self {
        Self {
            agent: agent(Some(patience)),
            ..Self::new(image)
        }
    }
    fn unreachable(&self, error: impl std::fmt::Display) -> String {
        format!(
            "Could not download {} from {}: {error}.",
            self.name, self.registry
        )
    }
    fn sign_in(&mut self, asked: &str) -> Result {
        let (realm, query) = challenge(asked).ok_or_else(|| {
            format!(
                "{} wants a sign-in that Trine can't do. Only public images work.",
                self.registry
            )
        })?;
        let answer = self.agent.get(&realm).query_pairs(query).call();
        let answer = answer.map_err(|e| self.unreachable(e))?;
        let mut answer = self.refusal(answer)?;
        let answer: Value =
            serde_json::from_reader(answer.body_mut().as_reader().take(LARGEST_TEXT))
                .map_err(|e| self.unreachable(e))?;
        let token = answer["token"].as_str().or(answer["access_token"].as_str());
        self.token = token.map(|t| format!("Bearer {t}"));
        Ok(())
    }
    fn refusal(&self, answer: Response<Body>) -> Result<Response<Body>> {
        let name = &self.name;
        Err(match answer.status() {
            status if status.is_success() => return Ok(answer),
            StatusCode::TOO_MANY_REQUESTS if self.registry == DOCKER => format!(
                "Docker Hub allows only so many downloads in a few hours, and this address has used \
                 them up. Try {name} again in a few hours, or use the same image from another \
                 registry, such as ghcr.io or quay.io."
            ),
            StatusCode::TOO_MANY_REQUESTS => {
                format!(
                    "{} is asked too often. Try {name} again in a while.",
                    self.registry
                )
            }
            StatusCode::NOT_FOUND | StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
                format!("There is no public image {name}. Check its name and tag.")
            }
            status => self.unreachable(format_args!("it answered {status}")),
        })
    }
    fn get(&mut self, what: &str) -> Result<Response<Body>> {
        let url = format!("{}/{what}", self.base);
        let mut tries = 1;
        loop {
            let mut request = self.agent.get(&url).header(header::ACCEPT, KINDS);
            if let Some(token) = &self.token {
                request = request.header(header::AUTHORIZATION, token);
            }
            let answer = request.call().map_err(|e| self.unreachable(e))?;
            let asked = answer.headers().get(header::WWW_AUTHENTICATE);
            match asked.and_then(|a| a.to_str().ok()) {
                Some(asked)
                    if answer.status() == StatusCode::UNAUTHORIZED && self.token.is_none() =>
                {
                    self.sign_in(asked)?;
                    if self.token.is_none() {
                        return self.refusal(answer);
                    }
                }
                // Most registries only mean for a moment. Docker Hub means for hours.
                _ if answer.status() == StatusCode::TOO_MANY_REQUESTS
                    && self.registry != DOCKER
                    && tries < ATTEMPTS =>
                {
                    std::thread::sleep(Duration::from_secs(2 * u64::from(tries)));
                    tries += 1;
                }
                _ => return self.refusal(answer),
            }
        }
    }
    fn text(&mut self, what: &str, wanted: Option<&str>) -> Result<(String, Vec<u8>)> {
        let mut answer = self.get(what)?;
        let mut bytes = vec![];
        let mut body = answer.body_mut().as_reader().take(LARGEST_TEXT + 1);
        body.read_to_end(&mut bytes)
            .map_err(|e| self.unreachable(e))?;
        let digest = digest(&bytes);
        if bytes.len() as u64 > LARGEST_TEXT || wanted.is_some_and(|w| w != digest) {
            return Err(self.unreachable("it sent something else than was asked for"));
        }
        Ok((digest, bytes))
    }
    /// What this machine needs from the image, with its digest. A tag or an index leads to it.
    pub fn manifest(&mut self, wanted: &str) -> Result<(String, Contents)> {
        self.resolve(wanted)
            .map(|(digest, contents, _)| (digest, contents))
    }
    fn resolve(&mut self, wanted: &str) -> Result<(String, Contents, String)> {
        let expected = wanted.contains(':').then_some(wanted);
        let (digest, bytes) = self.text(&format!("manifests/{wanted}"), expected)?;
        let value: Value = serde_json::from_slice(&bytes).map_err(|e| self.unreachable(e))?;
        if let Some(choices) = value["manifests"].as_array() {
            let ours = choices.iter().find(|m| {
                m["platform"]["os"] == "linux" && m["platform"]["architecture"] == self.architecture
            });
            let ours = ours.and_then(|m| m["digest"].as_str());
            let ours = ours.ok_or_else(|| self.not_for_us())?;
            hex(ours)?;
            let (platform, bytes) = self.text(&format!("manifests/{ours}"), Some(ours))?;
            return Ok((platform, self.contents(&bytes)?, digest));
        }
        Ok((digest.clone(), self.contents(&bytes)?, digest))
    }
    fn contents(&self, bytes: &[u8]) -> Result<Contents> {
        let contents: Contents = serde_json::from_slice(bytes)
            .map_err(|_| format!("{} is in a form Trine can't read.", self.name))?;
        for piece in contents.layers.iter().chain([&contents.config]) {
            hex(&piece.digest)?;
        }
        Ok(contents)
    }
    pub fn settings(&mut self, piece: &Piece) -> Result<Value> {
        let (_, bytes) = self.text(&format!("blobs/{}", piece.digest), Some(&piece.digest))?;
        let settings: Value = serde_json::from_slice(&bytes).map_err(|e| self.unreachable(e))?;
        // An image that is for one kind of computer only has no list to choose from.
        match settings["architecture"].as_str() {
            Some(made_for) if made_for != self.architecture => Err(self.not_for_us()),
            _ => Ok(settings),
        }
    }
    fn not_for_us(&self) -> String {
        format!(
            "{} isn't made for this kind of computer (linux/{}).",
            self.name, self.architecture
        )
    }
    /// `progress` gets the bytes so far.
    pub fn layer(&mut self, piece: &Piece, to: &Path, progress: &mut dyn FnMut(u64)) -> Result {
        if piece.size > LARGEST_LAYER {
            return Err(format!("{} is too big.", self.name));
        }
        let mut attempt = 1;
        loop {
            let answer = self.get(&format!("blobs/{}", piece.digest))?;
            let mut file = File::create(to).map_err(|e| format!("{}: {e}", to.display()))?;
            let body = answer.into_body().into_reader();
            match checked(body, &mut file, piece, progress) {
                Ok(()) => return Ok(()),
                Err(e) if attempt == ATTEMPTS || e.kind() == io::ErrorKind::StorageFull => {
                    return Err(self.unreachable(e));
                }
                Err(_) => std::thread::sleep(Duration::from_secs(attempt.into())),
            }
            attempt += 1;
        }
    }
}
fn checked(
    from: impl Read,
    to: &mut impl Write,
    piece: &Piece,
    progress: &mut dyn FnMut(u64),
) -> io::Result<()> {
    let mut from = from.take(piece.size + 1);
    let mut hash = Sha256::new();
    let mut done = 0;
    let mut buffer = vec![0; 1 << 17];
    loop {
        let n = from.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
        to.write_all(&buffer[..n])?;
        done += n as u64;
        progress(done);
    }
    if done != piece.size || name_of(hash.finalize().as_slice()) != piece.digest {
        return Err(io::Error::other("a part arrived damaged"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_checks_reject_other_hosts_and_unknown_architectures_before_lookup() {
        for image in [
            "example.org/owner/image:1",
            "docker.io.example.org/owner/image:1",
            "docker.io/owner/image:..",
            "ghcr.io/owner/image:1@sha256:abc",
        ] {
            assert!(check_image(image, "x86_64").is_err());
        }
        assert_eq!(
            check_image("docker.io/owner/image:1", "unknown").unwrap_err(),
            "Unknown server architecture."
        );
    }

    #[test]
    fn registries_say_where_to_sign_in() {
        let (realm, query) = challenge(
            r#"Bearer realm="https://auth.docker.io/token",service="registry.docker.io",scope="repository:a/b:pull,push""#,
        )
        .unwrap();
        assert_eq!(realm, "https://auth.docker.io/token");
        assert_eq!(
            query[1],
            ("scope".into(), "repository:a/b:pull,push".into())
        );
        assert!(challenge(r#"Bearer realm="http://auth.example.org""#).is_none());
        assert!(challenge(r#"Basic realm="https://x.org""#).is_none());
    }
    #[test]
    fn only_what_was_asked_for_is_kept() {
        let piece = |bytes: &[u8], size| Piece {
            digest: digest(bytes),
            size,
        };
        let get = |sent: &[u8], piece| checked(sent, &mut vec![], &piece, &mut |_| {});
        assert!(get(b"layer", piece(b"layer", 5)).is_ok());
        assert!(get(b"other", piece(b"layer", 5)).is_err());
        assert!(get(b"laye", piece(b"layer", 5)).is_err());
        assert!(get(b"layers", piece(b"layer", 5)).is_err());
        assert!(get(b"layer", piece(b"layer", 9)).is_err());
    }
    #[test]
    fn registries_on_the_own_network_are_refused() {
        let config = Agent::config_builder().proxy(None).build();
        let resolver = PublicOnly(DefaultResolver::default());
        let agent = Agent::with_parts(config, DefaultConnector::default(), resolver);
        for url in [
            "https://localhost/v2/",
            "https://127.0.0.1:5000/v2/",
            "https://[::1]/",
        ] {
            let error = agent.get(url).call().unwrap_err().to_string();
            assert!(error.contains(PRIVATE), "{url}: {error}");
        }
    }
    #[test]
    fn digests_are_safe_as_file_names() {
        assert!(hex(&digest(b"")).is_ok());
        assert!(hex("sha256:../../../../etc/passwd").is_err());
        assert!(hex(&digest(b"").to_uppercase()).is_err());
        assert!(hex(&format!("sha512:{}", "a".repeat(64))).is_err());
    }
}
