//! The way from a paired device to its box.
use crate::{
    ALPN, ASK, Ask, Greeting, Hello, Key, PING, SHUT_OUT, WEB, Welcome, builder, shut_out,
};
use iroh::{
    Endpoint,
    endpoint::{Connection, ConnectionError, RecvStream, SendStream},
};
use std::{
    error::Error,
    io,
    net::{Ipv4Addr, Ipv6Addr},
    sync::{Arc, Weak},
    time::{Duration, SystemTime},
};
use tokio::{
    io::{AsyncReadExt, copy_bidirectional, join},
    net::{TcpListener, TcpStream},
    runtime::Runtime,
    sync::Mutex,
    time::{sleep, timeout},
};
use trine_core::api::{Code, Failure, Request};

const DIAL: Duration = Duration::from_secs(20);
const ANSWER: Duration = Duration::from_secs(60);
const REPLY_BYTES: usize = 32 * 1024 * 1024;
/// After this long without use, it may have ended without a word: a laptop slept.
const STALE: Duration = Duration::from_secs(20);
const PONG: Duration = Duration::from_secs(3);
/// After this long it is given up, so that agents that wait for their user hold no connections.
const IDLE: Duration = Duration::from_secs(300);
/// It had been sent, so asking again could do it twice.
pub const LEFT_OPEN: &str = "What was asked may still have been done: look at `trine status` and `trine changes` before asking again.";

/// Connects when it is first needed, and again when it has to.
pub struct Link {
    runtime: Runtime,
    way: Arc<Way>,
}
struct Way {
    key: Key,
    open: Mutex<Option<Open>>,
}
struct Open {
    endpoint: Endpoint,
    connection: Connection,
    welcome: Welcome,
    /// By the wall clock, which goes on while the computer sleeps.
    used: SystemTime,
}
fn away(message: impl Into<String>) -> Failure {
    Failure {
        code: Code::Internal,
        message: message.into(),
    }
}
/// Whether the server ended the connection because its owner shut this device out.
fn says_shut_out(e: &ConnectionError) -> bool {
    matches!(e, ConnectionError::ApplicationClosed(end) if end.error_code == SHUT_OUT.into())
}
/// What to say when an answer didn't come.
fn lost(e: impl Error + 'static) -> Failure {
    let mut why: Option<&(dyn Error + 'static)> = Some(&e);
    while let Some(e) = why {
        if e.downcast_ref().is_some_and(says_shut_out) {
            return shut_out();
        }
        why = e.source();
    }
    away(format!(
        "The connection to the server broke: {e}. {LEFT_OPEN}"
    ))
}
fn runtime() -> Result<Runtime, Failure> {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|e| away(format!("Can't start: {e}")))
}

impl Link {
    pub fn new(key: Key) -> Result<Self, Failure> {
        Ok(Self {
            runtime: runtime()?,
            way: Arc::new(Way {
                key,
                open: Mutex::default(),
            }),
        })
    }
    /// Uses up the code. What it gives is this device's key from now on, and who it is there. A chat
    /// says what its `app` calls itself.
    pub fn join(code: &Key, app: Option<&str>) -> Result<(Key, Welcome), Failure> {
        let secret = code.secret.clone();
        let hello = match app {
            Some(app) => Hello::Chat {
                code: secret,
                app: app.into(),
            },
            None => Hello::Code(secret),
        };
        Self::join_with(code, &hello)
    }
    fn join_with(code: &Key, hello: &Hello) -> Result<(Key, Welcome), Failure> {
        runtime()?.block_on(async {
            let Open {
                endpoint,
                mut welcome,
                ..
            } = dial(code, hello).await?;
            let _ = timeout(PONG, endpoint.close()).await;
            let secret = welcome
                .token
                .take()
                .ok_or_else(|| away("The server gave no key."))?;
            let at = code.at.clone();
            Ok((Key { secret, at }, welcome))
        })
    }
    /// The line that the engine answers, for the program that calls itself `agent`.
    pub fn ask(&self, agent: String, request: Request) -> Result<String, Failure> {
        let ask = serde_json::to_vec(&Ask { agent, request }).expect("requests are plain data");
        self.runtime.block_on(async {
            let (mut send, mut recv) = self.way.stream(ASK).await?;
            let answer = timeout(ANSWER, async {
                send.write_all(&ask).await.map_err(lost)?;
                let _ = send.finish();
                recv.read_to_end(REPLY_BYTES).await.map_err(lost)
            });
            let reply = answer.await.map_err(|_| {
                away(format!(
                    "Trine didn't answer within {} seconds, so the server may be very busy. {LEFT_OPEN}",
                    ANSWER.as_secs()
                ))
            })??;
            String::from_utf8(reply).map_err(lost)
        })
    }
    /// Who the server takes this device for. It connects for that.
    pub fn welcome(&self) -> Result<Welcome, Failure> {
        self.runtime.block_on(async {
            self.way.stream(PING).await?;
            let open = self.way.open.lock().await;
            let open = open.as_ref().ok_or_else(|| away("The connection broke."))?;
            Ok(open.welcome.clone())
        })
    }
    /// Lets browsers on this computer reach the server's web server at its own port, until the
    /// process ends. `tell` hears when the way to the server breaks, and when it is there again.
    pub fn serve_web(&self, port: u16, tell: impl Fn(Option<Failure>)) -> Result<(), Failure> {
        self.runtime.block_on(async {
            let busy = |_| {
                away(format!(
                    "Something on this computer already uses port {port}. Stop it, then try again."
                ))
            };
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await;
            let listener = listener.map_err(busy)?;
            // Browsers try this one first where it exists.
            let second = TcpListener::bind((Ipv6Addr::LOCALHOST, port)).await.ok();
            tell(None);
            let mut broken = false;
            loop {
                let browser = tokio::select! {
                    browser = listener.accept() => browser,
                    browser = accept(second.as_ref()) => browser,
                };
                let Ok((browser, _)) = browser else {
                    sleep(Duration::from_millis(200)).await;
                    continue;
                };
                match self.way.stream(WEB).await {
                    Ok(stream) => {
                        if std::mem::take(&mut broken) {
                            tell(None);
                        }
                        tokio::spawn(carry(browser, stream));
                    }
                    Err(failure) if failure.code == Code::SignIn => return Err(failure),
                    Err(failure) => {
                        if !std::mem::replace(&mut broken, true) {
                            tell(Some(failure));
                        }
                    }
                }
            }
        })
    }
}
async fn accept(listener: Option<&TcpListener>) -> io::Result<(TcpStream, std::net::SocketAddr)> {
    match listener {
        Some(listener) => listener.accept().await,
        None => std::future::pending().await,
    }
}
async fn carry(mut browser: TcpStream, (send, recv): (SendStream, RecvStream)) {
    let _ = browser.set_nodelay(true);
    let mut server = join(recv, send);
    let _ = copy_bidirectional(&mut browser, &mut server).await;
}

impl Way {
    /// A new stream of that kind, over the connection there is or a new one.
    async fn stream(self: &Arc<Self>, kind: u8) -> Result<(SendStream, RecvStream), Failure> {
        let mut open = self.open.lock().await;
        // Without any device left the server listens no more, so dialling would only end in a guess.
        if let Some(there) = open.as_ref()
            && there
                .connection
                .close_reason()
                .as_ref()
                .is_some_and(says_shut_out)
        {
            return Err(shut_out());
        }
        if let Some(there) = open.as_mut()
            && there.works().await
            && let Ok(stream) = there.stream(kind).await
        {
            return Ok(stream);
        }
        if let Some(old) = open.take() {
            tokio::spawn(async move { old.endpoint.close().await });
        }
        let new = dial(&self.key, &Hello::Token(self.key.secret.clone())).await?;
        let stream = open.insert(new).stream(kind).await;
        tokio::spawn(end_when_idle(Arc::downgrade(self)));
        stream.map_err(|e| away(format!("The connection to the server broke: {e}")))
    }
}
impl Open {
    async fn works(&mut self) -> bool {
        if self.connection.close_reason().is_some() {
            return false;
        }
        let idle = self.used.elapsed().unwrap_or(STALE);
        if idle < STALE {
            return true;
        }
        let ping = async {
            let (_send, mut recv) = self.stream(PING).await?;
            recv.read_u8().await
        };
        matches!(timeout(PONG, ping).await, Ok(Ok(PING)))
    }
    async fn stream(&mut self, kind: u8) -> io::Result<(SendStream, RecvStream)> {
        let open = timeout(DIAL, self.connection.open_bi()).await?;
        let (mut send, recv) = open.map_err(io::Error::other)?;
        send.write_all(&[kind]).await?;
        self.used = SystemTime::now();
        Ok((send, recv))
    }
}
/// Also ends itself, once another connection took the place of this one: that has its own.
async fn end_when_idle(way: Weak<Way>) {
    loop {
        sleep(IDLE / 5).await;
        let Some(way) = way.upgrade() else { return };
        let mut open = way.open.lock().await;
        let Some(there) = open.as_ref() else { return };
        if there.used.elapsed().is_ok_and(|idle| idle < IDLE) {
            continue;
        }
        if let Some(old) = open.take() {
            drop(open);
            old.endpoint.close().await;
        }
        return;
    }
}

async fn dial(key: &Key, hello: &Hello) -> Result<Open, Failure> {
    let endpoint = builder(key.at.relay.as_ref(), 0).bind().await;
    let endpoint = endpoint.map_err(|e| away(format!("Can't use the network here: {e:#}")))?;
    let greeted = timeout(DIAL, async {
        let connection = loop {
            match endpoint.connect(key.at.clone(), ALPN).await {
                Ok(connection) => break connection,
                // The server opened its door for this code only just now, and may not be known yet.
                Err(_) if !matches!(hello, Hello::Token(_)) => sleep(Duration::from_secs(1)).await,
                Err(e) => return Err(format!("{e:#}")),
            }
        };
        let hello = async {
            let (mut send, mut recv) = connection.open_bi().await.map_err(io::Error::other)?;
            send.write_all(&serde_json::to_vec(hello)?).await?;
            send.finish().map_err(io::Error::other)?;
            let line = recv.read_to_end(64 * 1024).await;
            Ok::<Greeting, io::Error>(serde_json::from_slice(&line.map_err(io::Error::other)?)?)
        };
        let greeting = hello.await.map_err(|e| e.to_string())?;
        Ok::<_, String>((connection, greeting))
    })
    .await;
    let why = match greeted {
        Ok(Ok((connection, Ok(welcome)))) => {
            return Ok(Open {
                endpoint,
                connection,
                welcome,
                used: SystemTime::now(),
            });
        }
        Ok(Ok((_, Err(failure)))) => {
            let _ = timeout(PONG, endpoint.close()).await;
            return Err(failure);
        }
        Ok(Err(why)) => why,
        Err(_) => "no answer in time".into(),
    };
    // Whether this end is in order tells where to look.
    let online = timeout(Duration::from_secs(5), endpoint.online()).await;
    let _ = timeout(PONG, endpoint.close()).await;
    Err(away(match (online, &key.at.relay) {
        (Ok(()), _) => format!(
            "Your Trine server doesn't answer. It may be off or have no internet, or it lets no device in any more. On the server, `trine doctor` tells more. ({why})"
        ),
        (Err(_), Some(relay)) => format!(
            "This computer can't reach the relay {relay}, which leads to your Trine server. ({why})"
        ),
        (Err(_), None) => format!(
            "This computer can't reach the relays that lead to your Trine server. Is it online? A cloud session needs an environment whose network settings allow *.iroh.link. ({why})"
        ),
    }))
}

#[cfg(test)]
impl Link {
    /// What a person's device does, in its browser.
    pub(crate) fn join_as_person(code: &Key, passkey: String) -> Result<(Key, Welcome), Failure> {
        let hello = Hello::Person {
            code: code.secret.clone(),
            passkey,
        };
        Self::join_with(code, &hello)
    }
    pub(crate) fn breaks(&self) {
        let open = self.way.open.blocking_lock();
        let connection = &open.as_ref().expect("connected").connection;
        connection.close(0u32.into(), b"a test");
    }
    pub(crate) fn is_closed(&self) -> bool {
        let open = self.way.open.blocking_lock();
        let connection = &open.as_ref().expect("connected").connection;
        connection.close_reason().is_some()
    }
    pub(crate) fn sleeps(&self) {
        let mut open = self.way.open.blocking_lock();
        open.as_mut().expect("connected").used = SystemTime::UNIX_EPOCH;
    }
}
