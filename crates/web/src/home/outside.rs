//! What the address needs from outside: DuckDNS and Let's Encrypt.
use super::{Keeper, here, leads_to, provider, read_private, write_private};
use http_body_util::{BodyExt, Limited};
use hyper::{Request, body::Bytes};
use hyper_rustls::{HttpsConnector, HttpsConnectorBuilder};
use hyper_util::{
    client::legacy::{Client, connect::HttpConnector},
    rt::TokioExecutor,
};
use instant_acme::{
    Account, AccountCredentials, AuthorizationStatus, BodyWrapper, BytesResponse, ChallengeType,
    Error, HttpClient, Identifier, LetsEncrypt, NewAccount, NewOrder, OrderStatus, Problem,
    RetryPolicy,
};
use std::{net::Ipv4Addr, path::Path, pin::Pin, sync::Arc, time::Duration};
use tokio::time::{sleep, timeout};
use tokio_rustls::rustls::{ClientConfig, DEFAULT_VERSIONS, RootCertStore};

/// Why it didn't work, for the owner.
pub(super) struct Trouble {
    pub why: String,
    /// Trying again doesn't help.
    pub sure: bool,
}
impl Trouble {
    pub fn sure(why: impl Into<String>) -> Self {
        let why = why.into();
        Self { why, sure: true }
    }
    pub fn maybe(why: impl Into<String>) -> Self {
        let why = why.into();
        Self { why, sure: false }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Waits {
    /// Until DuckDNS's servers all have a new text.
    pub first: Duration,
    /// Let's Encrypt asks for both names at the same place. It may keep the first text a minute.
    pub next: Duration,
    /// How long Let's Encrypt may take for each thing.
    pub answer: Duration,
    /// Between two rounds while something is open yet, when all is well, and after repeated failures.
    pub look: Duration,
    pub settled: Duration,
    pub later: Duration,
    /// How long it may take until the name is found.
    pub patience: Duration,
}
type Find = dyn Fn(&str, Ipv4Addr) -> bool + Send + Sync;
type Web = Client<HttpsConnector<HttpConnector>, BodyWrapper<Bytes>>;

pub(super) struct Outside {
    pub duck: String,
    pub acme: String,
    /// Where this server is at home, and whether a name leads there.
    pub here: Arc<dyn Fn() -> Option<Ipv4Addr> + Send + Sync>,
    pub find: Arc<Find>,
    pub waits: Waits,
    web: Web,
}
impl Default for Outside {
    fn default() -> Self {
        let mut roots = RootCertStore::empty();
        roots.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
        Self::trusting(roots)
    }
}
impl Outside {
    pub fn trusting(roots: RootCertStore) -> Self {
        let tls = ClientConfig::builder_with_provider(provider())
            .with_protocol_versions(DEFAULT_VERSIONS)
            .expect("ring has all of them")
            .with_root_certificates(roots)
            .with_no_client_auth();
        let connector = HttpsConnectorBuilder::new()
            .with_tls_config(tls)
            .https_or_http()
            .enable_http1()
            .build();
        Self {
            duck: "https://www.duckdns.org".into(),
            acme: LetsEncrypt::Production.url().into(),
            here: Arc::new(here),
            find: Arc::new(leads_to),
            waits: Waits {
                first: Duration::from_secs(20),
                next: Duration::from_secs(75),
                answer: Duration::from_secs(90),
                look: Duration::from_secs(20),
                settled: Duration::from_secs(5 * 60),
                later: Duration::from_secs(20 * 60),
                patience: Duration::from_secs(3 * 60),
            },
            web: Client::builder(TokioExecutor::new()).build(connector),
        }
    }
    /// Says something to DuckDNS. What goes there holds the token, so no error names it.
    pub async fn duck(&self, name: &str, token: &str, what: &str) -> Result<(), Trouble> {
        let url = format!("{}/update?domains={name}&token={token}&{what}", self.duck);
        let ask = async {
            let request = Request::get(url).body(BodyWrapper::default()).ok()?;
            let answer = self.web.request(request).await.ok()?;
            let body = Limited::new(answer.into_body(), 1024)
                .collect()
                .await
                .ok()?;
            Some(body.to_bytes())
        };
        match timeout(Duration::from_secs(20), ask).await {
            Ok(Some(said)) if said.starts_with(b"OK") => Ok(()),
            Ok(Some(said)) if said.starts_with(b"KO") => Err(Trouble::sure(format!(
                "DuckDNS doesn't know `{name}` with that token. Add `{name}` at duckdns.org, or give the address again with the token from there."
            ))),
            _ => Err(Trouble::maybe(
                "DuckDNS doesn't answer. Is this server connected to the internet?",
            )),
        }
    }
    async fn account(&self, folder: &Path) -> Result<Account, Trouble> {
        const FILE: &str = "account.json";
        let kept = read_private(&folder.join(FILE));
        let builder = || Account::builder_with_http(Box::new(Asks(self.web.clone())));
        if let Some(known) = kept.and_then(|text| serde_json::from_str(&text).ok()) {
            let known: AccountCredentials = known;
            return builder().from_credentials(known).await.map_err(trouble);
        }
        // The owner accepted these terms with the change.
        let new = NewAccount {
            contact: &[],
            terms_of_service_agreed: true,
            only_return_existing: false,
        };
        let made = builder().create(&new, self.acme.clone(), None).await;
        let (account, credentials) = made.map_err(trouble)?;
        let text = serde_json::to_string(&credentials)
            .map_err(|_| Trouble::sure("The account at Let's Encrypt can't be kept."))?;
        write_private(folder, FILE, &text).map_err(Trouble::sure)?;
        Ok(account)
    }
    /// A key and a certificate for the name and all that are one below it.
    pub async fn certificate(&self, keeper: &Keeper) -> Result<String, Trouble> {
        let (name, progress) = (&keeper.name, &keeper.progress);
        progress.step("Asking Let's Encrypt for a certificate.");
        let account = self.account(&keeper.folder).await?;
        let names = [name.to_owned(), format!("*.{name}")].map(Identifier::Dns);
        let mut order = account
            .new_order(&NewOrder::new(&names))
            .await
            .map_err(trouble)?;
        let mut shown = 0;
        for n in 0..names.len() {
            let mut checks = order.authorizations();
            for _ in 0..n {
                checks.next().await;
            }
            let Some(check) = checks.next().await else {
                break;
            };
            let mut check = check.map_err(trouble)?;
            if check.status == AuthorizationStatus::Valid {
                continue;
            }
            let Some(mut asked) = check.challenge(ChallengeType::Dns01) else {
                return Err(Trouble::maybe("Let's Encrypt can't check this name."));
            };
            let text = asked.key_authorization().dns_value();
            keeper.say(&format!("txt={text}")).await?;
            let (wait, doing) = match shown {
                0 => (self.waits.first, "the name is"),
                _ => (self.waits.next, "the names of the apps are"),
            };
            progress.step(&format!(
                "Showing Let's Encrypt that {doing} yours. That takes a minute or two."
            ));
            sleep(wait).await;
            asked.set_ready().await.map_err(trouble)?;
            shown += 1;
            // There is room for one text, so this one has to be seen before the next goes there.
            let mut checks = order.authorizations();
            for _ in 0..n {
                checks.next().await;
            }
            let Some(Ok(mut check)) = checks.next().await else {
                break;
            };
            let valid = async {
                loop {
                    sleep(self.waits.answer / 45).await;
                    let state = check.refresh().await.map_err(trouble)?;
                    match state.status {
                        AuthorizationStatus::Valid => return Ok(()),
                        AuthorizationStatus::Pending => {}
                        _ => {
                            let mut errors = state.challenges.iter().map(|one| &one.error);
                            let error = errors.find_map(Option::as_ref);
                            return Err(Trouble::maybe(said(error)));
                        }
                    }
                }
            };
            let late = Trouble::maybe("Let's Encrypt took too long.");
            let seen = timeout(self.waits.answer, valid).await;
            seen.unwrap_or(Err(late))?;
        }
        progress.step("Fetching the certificate.");
        let patience = RetryPolicy::new().timeout(self.waits.answer);
        if order.poll_ready(&patience).await.map_err(trouble)? != OrderStatus::Ready {
            return Err(Trouble::maybe(said(order.state().error.as_ref())));
        }
        let key = order.finalize().await.map_err(trouble)?;
        let chain = order.poll_certificate(&patience).await.map_err(trouble)?;
        let _ = keeper.say("txt=-&clear=true").await;
        Ok(key + &chain)
    }
}
fn said(problem: Option<&Problem>) -> String {
    let detail = problem.and_then(|problem| problem.detail.as_deref());
    format!(
        "Let's Encrypt says: {}",
        detail.unwrap_or("it can't confirm the name.")
    )
}
fn trouble(error: Error) -> Trouble {
    match error {
        Error::Api(problem) => {
            let kind = problem.r#type.as_deref().unwrap_or_default();
            // It says until when.
            let sure = kind.ends_with(":rateLimited");
            let why = said(Some(&problem));
            Trouble { why, sure }
        }
        Error::Timeout(_) => Trouble::maybe("Let's Encrypt took too long."),
        _ => Trouble::maybe(
            "Let's Encrypt doesn't answer. Is this server connected to the internet?",
        ),
    }
}

struct Asks(Web);
impl HttpClient for Asks {
    fn request(
        &self,
        request: Request<BodyWrapper<Bytes>>,
    ) -> Pin<Box<dyn Future<Output = Result<BytesResponse, Error>> + Send>> {
        let answer = self.0.request(request);
        Box::pin(async move {
            match timeout(Duration::from_secs(30), answer).await {
                Ok(Ok(answer)) => Ok(answer.into()),
                Ok(Err(e)) => Err(Error::Other(Box::new(e))),
                Err(e) => Err(Error::Other(Box::new(e))),
            }
        })
    }
}
