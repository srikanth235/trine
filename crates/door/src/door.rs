//! `trine door`, on the box.
use crate::{
    ALPN, ASK, Ask, Greeting, Hello, PING, Place, SHUT_OUT, WEB, Welcome, builder, room, shut_out,
};
use iroh::{
    Endpoint, SecretKey,
    endpoint::{Connection, Incoming, RecvStream, SendStream},
};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs::{self, DirBuilder, OpenOptions},
    io::{self, ErrorKind, Write},
    net::{IpAddr, Ipv4Addr, SocketAddr},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, copy_bidirectional, join},
    net::{TcpStream, UnixStream},
    sync::Semaphore,
    time::{sleep, timeout},
};
use trine_core::{
    api::{self, Code, Envelope, Failure, PlaceKind, Reply, Request},
    config::Config,
    paths::Paths,
    relay,
};

/// An app file of 64 KiB, with every character escaped.
const LONGEST: usize = 512 * 1024;
const REPLY_BYTES: u64 = 32 * 1024 * 1024;
const HELLO_BYTES: usize = 1024;
/// How long someone may take to say who they are, and how many may do so at once.
const HELLO: Duration = Duration::from_secs(10);
const STRANGERS: usize = 32;
const CONNECTIONS: usize = 256;
/// Requests and browser connections that one device has open.
const STREAMS: u32 = 64;
const ENGINE: Duration = Duration::from_secs(60);

pub fn run(paths: &Paths, config: &Config) -> Result<(), String> {
    let key = key(&paths.door())?;
    let relay = config.relay.as_ref().map(|url| {
        url.parse()
            .map_err(|_| format!("`relay` in the settings isn't an address: {url}"))
    });
    let mut web = config.listen;
    if web.ip().is_unspecified() {
        web.set_ip(IpAddr::V4(Ipv4Addr::LOCALHOST));
    }
    let door = Arc::new(Door {
        engine: paths.engine(),
        web,
        at: Place {
            id: key.public(),
            relay: relay.transpose()?,
        },
        known: Mutex::default(),
        strangers: Semaphore::new(STRANGERS),
        connections: Semaphore::new(CONNECTIONS),
    });
    tokio::runtime::Runtime::new()
        .map_err(|e| format!("The door can't start: {e}"))?
        .block_on(door.stand(&key))
}

/// What makes this box this box to its devices. It is made once.
fn key(dir: &Path) -> Result<SecretKey, String> {
    let file = dir.join("key");
    let at = |e: io::Error| format!("{}: {e}", file.display());
    match fs::read(&file) {
        Ok(bytes) => {
            let bytes: [u8; 32] = bytes
                .try_into()
                .map_err(|_| format!("{} is damaged.", file.display()))?;
            return Ok(SecretKey::from_bytes(&bytes));
        }
        Err(e) if e.kind() != ErrorKind::NotFound => return Err(at(e)),
        Err(_) => {}
    }
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).map_err(|e| format!("No random numbers: {e}"))?;
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .map_err(at)?;
    // Whole or not at all: another key would shut out every device.
    let new = dir.join("key.new");
    let write = || {
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&new)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        fs::rename(&new, dir.join("key"))
    };
    write().map_err(at)?;
    Ok(SecretKey::from_bytes(&bytes))
}

struct Door {
    engine: PathBuf,
    web: SocketAddr,
    at: Place,
    known: Mutex<Known>,
    strangers: Semaphore,
    connections: Semaphore,
}
/// What the engine said last, and who is in.
#[derive(Default)]
struct Known {
    door: Option<api::Door>,
    inside: HashMap<usize, (String, Connection)>,
}
impl Known {
    fn device(&self, token: &str) -> Option<&api::Place> {
        self.door.as_ref()?.devices.get(token)
    }
}
/// As the engine keeps them.
fn hash(token: &str) -> String {
    let digest = Sha256::digest(token);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}
/// Whether a browser there reaches the web server. The engine says itself who may ask it.
fn browses(kind: PlaceKind) -> bool {
    matches!(kind, PlaceKind::Device | PlaceKind::Phone)
}
fn failure(code: Code, message: &str) -> Failure {
    let message = message.into();
    Failure { code, message }
}

impl Door {
    fn known(&self) -> MutexGuard<'_, Known> {
        self.known.lock().unwrap_or_else(|e| e.into_inner())
    }
    /// Goes on for as long as the process does. As long as nobody is let in, it calls nobody.
    async fn stand(self: Arc<Self>, key: &SecretKey) -> Result<(), String> {
        let mut open: Option<Endpoint> = None;
        let mut rooms = HashMap::new();
        let mut since = 0;
        let mut told = String::new();
        let mut misses = 0;
        loop {
            let tell = |told: &mut String, text: String| {
                if *told != text {
                    eprintln!("{text}");
                    *told = text;
                }
            };
            let needed = match self.learn(since).await {
                Ok((number, needed)) => {
                    since = number;
                    misses = 0;
                    needed
                }
                Err(e) => {
                    // It may only be starting.
                    misses += 1;
                    if misses > 5 {
                        tell(&mut told, format!("The engine doesn't answer: {e}"));
                    }
                    since = 0;
                    sleep(Duration::from_millis(200) * misses.min(10)).await;
                    continue;
                }
            };
            if let Err(e) = self.keep_rooms(&mut rooms).await {
                tell(&mut told, format!("Nobody can type a code now: {e}"));
            }
            match (&open, needed) {
                (None, true) => match self.bind(key).await {
                    Ok(endpoint) => {
                        tell(
                            &mut told,
                            "The door is open for connected devices and paired computers.".into(),
                        );
                        tokio::spawn(self.clone().receive(endpoint.clone()));
                        open = Some(endpoint);
                    }
                    Err(e) => {
                        tell(&mut told, format!("The door can't open: {e}"));
                        since = 0;
                        sleep(Duration::from_secs(5)).await;
                    }
                },
                (Some(endpoint), false) => {
                    endpoint.close().await;
                    open = None;
                    tell(&mut told, "Nobody is paired, so the door is closed.".into());
                }
                _ => {}
            }
        }
    }
    async fn bind(&self, key: &SecretKey) -> Result<Endpoint, String> {
        builder(self.at.relay.as_ref(), STREAMS)
            .secret_key(key.clone())
            .alpns(vec![ALPN.to_vec()])
            .bind()
            .await
            .map_err(|e| format!("{e:#}"))
    }
    /// Waits wherever a typed code leads to now, and nowhere else.
    async fn keep_rooms(
        self: &Arc<Self>,
        rooms: &mut HashMap<String, Endpoint>,
    ) -> Result<(), String> {
        let wanted = self.known().door.as_ref().map(|door| door.rooms.clone());
        let wanted = wanted.unwrap_or_default();
        for (_, room) in rooms.extract_if(|key, _| !wanted.contains(key)) {
            tokio::spawn(async move { room.close().await });
        }
        for key in wanted {
            if rooms.contains_key(&key) {
                continue;
            }
            let secret: SecretKey = key.parse().map_err(|_| "a key is damaged")?;
            let builder = room(self.at.relay.as_ref()).secret_key(secret);
            let endpoint = builder.alpns(vec![ALPN.to_vec()]).bind().await;
            let endpoint = endpoint.map_err(|e| format!("{e:#}"))?;
            tokio::spawn(self.clone().tell_where(endpoint.clone()));
            rooms.insert(key, endpoint);
        }
        Ok(())
    }
    /// Where the box is gives nobody anything. That it is said under this key is what the device goes by.
    async fn tell_where(self: Arc<Self>, room: Endpoint) {
        while let Some(incoming) = room.accept().await {
            let door = self.clone();
            tokio::spawn(async move {
                let Ok(_stranger) = door.strangers.try_acquire() else {
                    return incoming.refuse();
                };
                let told = async {
                    let connection = incoming.await.ok()?;
                    let mut send = connection.open_uni().await.ok()?;
                    send.write_all(door.at.to_string().as_bytes()).await.ok()?;
                    send.finish().ok()?;
                    // Until it is there.
                    send.stopped().await.ok()
                };
                let _ = timeout(HELLO, told).await;
            });
        }
    }
    /// Asks whom to let in, and shows out whoever isn't among them any more. The answer comes when
    /// something is different from when the number was `since`.
    async fn learn(&self, since: u64) -> io::Result<(u64, bool)> {
        let id = self.at.to_string();
        let envelope = Envelope {
            token: String::new(),
            agent: None,
            request: Request::Door { id, since },
        };
        let door = match serde_json::from_slice(&self.ask(&envelope).await?)? {
            Reply::Door(door) => door,
            Reply::Error(failure) => return Err(io::Error::other(failure.message)),
            _ => return Err(io::Error::other("it said something else")),
        };
        let mut known = self.known();
        known.inside.retain(|_, (token, connection)| {
            let stays = door.devices.contains_key(token);
            if !stays {
                connection.close(SHUT_OUT.into(), b"shut out");
            }
            stays
        });
        let needed = door.expects || !door.devices.is_empty();
        let since = door.since;
        known.door = Some(door);
        Ok((since, needed))
    }
    async fn ask(&self, envelope: &Envelope) -> io::Result<Vec<u8>> {
        let asked = async {
            let began = Instant::now();
            // Only a few connections can wait at a socket until they are taken in.
            let mut stream = loop {
                match UnixStream::connect(&self.engine).await {
                    Err(e) if relay::full(&e, began.elapsed()) => {
                        sleep(Duration::from_millis(2)).await;
                    }
                    done => break done?,
                }
            };
            let mut line = serde_json::to_vec(envelope)?;
            line.push(b'\n');
            stream.write_all(&line).await?;
            let mut reply = vec![];
            let mut stream = BufReader::new(stream.take(REPLY_BYTES));
            stream.read_until(b'\n', &mut reply).await?;
            if reply.is_empty() {
                return Err(ErrorKind::UnexpectedEof.into());
            }
            Ok(reply)
        };
        timeout(ENGINE, asked).await?
    }

    async fn receive(self: Arc<Self>, endpoint: Endpoint) {
        while let Some(incoming) = endpoint.accept().await {
            let door = self.clone();
            tokio::spawn(async move { door.meet(incoming).await });
        }
    }
    async fn meet(self: Arc<Self>, incoming: Incoming) {
        let (Ok(stranger), Ok(_place)) =
            (self.strangers.try_acquire(), self.connections.try_acquire())
        else {
            return incoming.refuse();
        };
        let greeted = timeout(HELLO, async {
            let connection = incoming.await.ok()?;
            let (mut send, mut recv) = connection.accept_bi().await.ok()?;
            let hello = recv.read_to_end(HELLO_BYTES).await.ok()?;
            let (greeting, token) = self.greet(&hello).await;
            let line = serde_json::to_vec(&greeting).ok()?;
            send.write_all(&line).await.ok()?;
            send.finish().ok()?;
            if greeting.is_err() {
                // Closing at once could overtake the answer.
                let _ = send.stopped().await;
                connection.close(0u32.into(), b"not paired");
            }
            greeting.ok().map(|_| (connection, token))
        });
        let Ok(Some((connection, token))) = greeted.await else {
            return;
        };
        drop(stranger);
        self.attend(connection, token).await;
    }
    /// Also gives the token that the device is known by.
    async fn greet(&self, hello: &[u8]) -> (Greeting, String) {
        let (token, new) = match serde_json::from_slice(hello) {
            Ok(Hello::Token(token)) => (Ok(token), false),
            Ok(Hello::Code(code)) => (self.join(code, None, None).await, true),
            Ok(Hello::Chat { code, app }) => (self.join(code, Some(app), None).await, true),
            Ok(Hello::Person { code, passkey }) => {
                (self.join(code, None, Some(passkey)).await, true)
            }
            Err(_) => {
                let versions = "The server and this device speak different versions of Trine. Bring both to the newest one.";
                return (Err(failure(Code::Invalid, versions)), String::new());
            }
        };
        let token = match token {
            Ok(token) => token,
            Err(failure) => return (Err(failure), String::new()),
        };
        let known = self.known();
        let greeting = match known.device(&hash(&token)) {
            Some(place) => Ok(Welcome {
                name: place.name.clone(),
                port: browses(place.kind).then(|| self.web.port()),
                chat: place.kind == PlaceKind::Chat,
                person: place.person.clone(),
                token: new.then(|| token.clone()),
            }),
            None => Err(shut_out()),
        };
        (greeting, token)
    }
    async fn join(
        &self,
        code: String,
        name: Option<String>,
        passkey: Option<String>,
    ) -> Result<String, Failure> {
        let envelope = Envelope {
            token: String::new(),
            agent: None,
            request: Request::Join {
                code,
                name,
                passkey,
            },
        };
        let away = |_| failure(Code::Internal, "Trine's engine isn't answering.");
        let reply = self.ask(&envelope).await.map_err(away)?;
        let token = match serde_json::from_slice(&reply) {
            Ok(Reply::Joined(joined)) => joined.token,
            Ok(Reply::Error(failure)) => return Err(failure),
            _ => return Err(away(ErrorKind::InvalidData.into())),
        };
        self.learn(0).await.map_err(away)?;
        Ok(token)
    }
    /// Until the device leaves or is shut out.
    async fn attend(self: &Arc<Self>, connection: Connection, token: String) {
        let id = connection.stable_id();
        let web = {
            let mut known = self.known();
            let hash = hash(&token);
            // It may have been shut out in this moment.
            let Some(place) = known.device(&hash) else {
                return connection.close(SHUT_OUT.into(), b"shut out");
            };
            let web = browses(place.kind);
            known.inside.insert(id, (hash, connection.clone()));
            web
        };
        while let Ok((send, recv)) = connection.accept_bi().await {
            let (door, token) = (self.clone(), token.clone());
            tokio::spawn(async move { door.serve(send, recv, token, web).await });
        }
        self.known().inside.remove(&id);
    }
    /// An error here is a device that left.
    async fn serve(
        &self,
        mut send: SendStream,
        mut recv: RecvStream,
        token: String,
        web: bool,
    ) -> io::Result<()> {
        match timeout(HELLO, recv.read_u8()).await?? {
            PING => send.write_all(&[PING]).await?,
            ASK => {
                let ask = timeout(ENGINE, recv.read_to_end(LONGEST)).await?;
                let ask = ask.map_err(io::Error::other)?;
                let reply = match serde_json::from_slice::<Ask>(&ask) {
                    Ok(Ask { agent, request }) => {
                        // With its token on it, whatever it asks.
                        let agent = Some(agent);
                        let envelope = Envelope {
                            token,
                            agent,
                            request,
                        };
                        self.ask(&envelope).await.map_err(|_| {
                            failure(
                                Code::Internal,
                                "Trine's engine isn't answering. If it doesn't come back by itself, run `trine doctor` on the server.",
                            )
                        })
                    }
                    Err(e) => Err(failure(
                        Code::Invalid,
                        &format!("That isn't a request the server knows: {e}"),
                    )),
                };
                let reply = match reply {
                    Ok(reply) => reply,
                    Err(failure) => serde_json::to_vec(&Reply::Error(failure))?,
                };
                send.write_all(&reply).await?;
            }
            WEB if web => {
                let mut browser = join(recv, send);
                let mut server = TcpStream::connect(self.web).await?;
                let _ = server.set_nodelay(true);
                copy_bidirectional(&mut browser, &mut server).await?;
                return Ok(());
            }
            _ => return Ok(()),
        }
        send.finish().map_err(io::Error::other)
    }
}
