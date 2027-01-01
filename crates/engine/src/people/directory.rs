//! What Trine asks Pocket ID, over the socket of its web page. Only Trine has the key.
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    os::unix::net::UnixStream,
    path::PathBuf,
    time::Duration,
};
use trine_core::manifest::Role;

/// It answers in milliseconds, and people wait for some of this.
const PATIENCE: Duration = Duration::from_secs(5);
const MOST: u64 = 4 << 20;
/// Pocket ID gives whoever comes first its administrator's seat. Trine takes it, and nobody can
/// sign in as it.
const KEEPER: &str = "trine";
/// An app reads this claim to know whom it may make its administrator.
const ROLE_CLAIM: &str = "role";

type Result<T = ()> = std::result::Result<T, String>;

pub(crate) struct Directory {
    pub socket: PathBuf,
    pub key: String,
}
#[derive(Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub(crate) struct User {
    pub id: String,
    pub username: String,
    pub display_name: String,
    #[serde(default)]
    pub user_groups: Vec<Group>,
}
impl User {
    /// Someone put in no group by hand gets into nothing, which is what a viewer comes closest to.
    pub fn role(&self) -> Role {
        let is = |role: &&Role| self.user_groups.iter().any(|g| g.name == role.group());
        Role::ALL.iter().find(is).copied().unwrap_or(Role::Viewer)
    }
}
#[derive(Deserialize, Debug, Clone)]
pub(crate) struct Group {
    pub id: String,
    pub name: String,
}
/// An app as Pocket ID knows it.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Client {
    pub name: String,
    #[serde(rename = "callbackURLs")]
    pub callbacks: Vec<String>,
    #[serde(rename = "logoutCallbackURLs")]
    pub logout_callbacks: Vec<String>,
    #[serde(rename = "launchURL")]
    pub launch: String,
    /// It has no secret. That is so when Trine asks for it, or the app's page does from the browser. What
    /// proves the request then is `pkce`.
    pub is_public: bool,
    #[serde(rename = "pkceEnabled")]
    pub pkce: bool,
    pub is_group_restricted: bool,
    /// The owner agreed when they approved the app.
    pub skip_consent: bool,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct KnownClient {
    #[serde(flatten)]
    client: Client,
    #[serde(default)]
    allowed_user_groups: Vec<Group>,
}
#[derive(Deserialize)]
struct Named {
    id: String,
}

impl Directory {
    /// In HTTP/1.0, so that the answer simply ends.
    fn ask(&self, method: &str, path: &str, body: Option<&Value>) -> Result<(u16, Vec<u8>)> {
        let silent = |_| "Pocket ID doesn't answer. Look at the app `pocket-id`.".to_owned();
        let body = body.map(Value::to_string).unwrap_or_default();
        let mut stream = UnixStream::connect(&self.socket).map_err(silent)?;
        for set in [UnixStream::set_read_timeout, UnixStream::set_write_timeout] {
            set(&stream, Some(PATIENCE)).map_err(silent)?;
        }
        write!(
            stream,
            "{method} {path} HTTP/1.0\r\nHost: localhost\r\nX-API-Key: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            self.key,
            body.len()
        )
        .map_err(silent)?;
        let mut answer = vec![];
        stream.take(MOST).read_to_end(&mut answer).map_err(silent)?;
        let end = answer.windows(4).position(|w| w == b"\r\n\r\n");
        let status = std::str::from_utf8(&answer[..answer.len().min(12)])
            .ok()
            .and_then(|line| line.strip_prefix("HTTP/1.")?.get(2..)?.trim().parse().ok());
        match (end, status) {
            (Some(end), Some(status)) => Ok((status, answer.split_off(end + 4))),
            _ => Err("Pocket ID gave an answer that Trine can't read.".into()),
        }
    }
    fn send(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Vec<u8>> {
        let (status, answer) = self.ask(method, path, body)?;
        if status < 300 {
            return Ok(answer);
        }
        let why = serde_json::from_slice::<Value>(&answer).unwrap_or_default();
        Err(match why["detail"].as_str() {
            Some(why) => format!("Pocket ID refused this with {status}: {why}"),
            None if status == 503 => "Pocket ID is still starting. Try again in a moment.".into(),
            None => format!("Pocket ID refused this with {status} and gave no reason."),
        })
    }
    fn read<T: DeserializeOwned>(answer: &[u8]) -> Result<T> {
        serde_json::from_slice(answer)
            .map_err(|_| "Pocket ID gave an answer that Trine can't read.".into())
    }
    fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
        Self::read(&self.send("GET", path, None)?)
    }
    /// Some lists come in pages. A household fits on one.
    fn list<T: DeserializeOwned>(&self, path: &str) -> Result<Vec<T>> {
        #[derive(Deserialize)]
        struct Page {
            data: Vec<Value>,
            pagination: Pages,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Pages {
            total_pages: u32,
        }
        let (mut found, mut page) = (vec![], 1);
        loop {
            let at = format!("{path}?pagination[limit]=100&pagination[page]={page}");
            let got: Page = self.get(&at)?;
            found.extend(got.data);
            if page >= got.pagination.total_pages.min(50) {
                let bytes = Value::from(found).to_string();
                return Self::read(bytes.as_bytes());
            }
            page += 1;
        }
    }
    fn exists(&self, path: &str) -> Result<bool> {
        match self.ask("GET", path, None)?.0 {
            404 => Ok(false),
            status if status < 300 => Ok(true),
            status => Err(format!(
                "Pocket ID doesn't work right now. It said {status}."
            )),
        }
    }

    /// Takes the administrator's seat and makes the groups. It can be done again.
    pub fn prepare(&self) -> Result {
        let everyone: Vec<User> = self.list("/api/admin/users")?;
        if !everyone.iter().any(|user| user.username == KEEPER) {
            let keeper = json!({
                "username": KEEPER, "firstName": "Trine", "displayName": "Trine",
                "email": "trine@home.example", "emailVerified": true,
                "isAdmin": true, "disabled": true,
            });
            self.send("POST", "/api/admin/users", Some(&keeper))?;
        }
        if self.ask("GET", "/api/signup/setup", None)?.0 < 300 {
            return Err(
                "Pocket ID still lets whoever comes first become its administrator.".into(),
            );
        }
        let groups = self.groups()?;
        for role in Role::ALL {
            if groups.iter().any(|group| group.name == role.group()) {
                continue;
            }
            let group = json!({"name": role.group(), "friendlyName": role.group()});
            let made: Named =
                Self::read(&self.send("POST", "/api/admin/user-groups", Some(&group))?)?;
            // Immich knows these two words.
            let word = if role == Role::Admin { "admin" } else { "user" };
            self.send(
                "PUT",
                &format!("/api/admin/custom-claims/user-group/{}", made.id),
                Some(&json!([{"key": ROLE_CLAIM, "value": word}])),
            )?;
        }
        Ok(())
    }
    fn groups(&self) -> Result<Vec<Group>> {
        self.list("/api/admin/user-groups")
    }
    fn groups_of(&self, roles: &[Role]) -> Result<Vec<String>> {
        let groups = self.groups()?;
        let id = |role: &Role| {
            let group = groups.iter().find(|group| group.name == role.group());
            group
                .map(|group| group.id.clone())
                .ok_or_else(|| format!("Pocket ID has no group \"{}\".", role.group()))
        };
        roles.iter().map(id).collect()
    }

    pub fn users(&self) -> Result<Vec<User>> {
        let mut users: Vec<User> = self.list("/api/admin/users")?;
        users.retain(|user| user.username != KEEPER);
        Ok(users)
    }
    pub fn has_passkey(&self, user: &str) -> Result<bool> {
        let keys: Vec<Value> =
            self.get(&format!("/api/admin/users/{user}/webauthn-credentials"))?;
        Ok(!keys.is_empty())
    }
    pub fn add_user(&self, name: &str, title: &str, email: &str, role: Role) -> Result<String> {
        let user = json!({
            "username": name, "firstName": title, "displayName": title,
            "email": email, "emailVerified": true, "isAdmin": false,
            "userGroupIds": self.groups_of(&[role])?,
        });
        let made: Named = Self::read(&self.send("POST", "/api/admin/users", Some(&user))?)?;
        Ok(made.id)
    }
    pub fn set_role(&self, user: &str, role: Role) -> Result {
        let groups = json!({"userGroupIds": self.groups_of(&[role])?});
        let path = format!("/api/admin/users/{user}/user-groups");
        self.send("PUT", &path, Some(&groups)).map(drop)
    }
    /// Their sessions at Pocket ID end with it.
    pub fn remove_user(&self, user: &str) -> Result {
        self.send("DELETE", &format!("/api/admin/users/{user}"), None)
            .map(drop)
    }
    /// What signs them in once. It works for as long as `ttl` says, such as `24h`.
    pub fn one_time(&self, user: &str, ttl: &str) -> Result<String> {
        #[derive(Deserialize)]
        struct Token {
            token: String,
        }
        let path = format!("/api/admin/users/{user}/one-time-access-token");
        let ttl = json!({ "ttl": ttl });
        let made: Token = Self::read(&self.send("POST", &path, Some(&ttl))?)?;
        Ok(made.token)
    }
    /// Whether they ever signed in to that app.
    pub fn has_used(&self, user: &str, app: &str) -> Result<bool> {
        #[derive(Deserialize)]
        struct Used {
            client: Named,
        }
        let used: Vec<Used> = self.list(&format!("/api/admin/users/{user}/authorized-clients"))?;
        Ok(used.iter().any(|used| used.client.id == app))
    }

    /// Makes the app known as `wanted`, for these roles, or puts right what differs.
    pub fn register(&self, app: &str, wanted: &Client, who: &[Role]) -> Result {
        let path = format!("/api/admin/clients/{app}");
        let known: Option<KnownClient> = match self.ask("GET", &path, None)? {
            (404, _) => None,
            (status, answer) if status < 300 => Some(Self::read(&answer)?),
            (status, _) => {
                return Err(format!(
                    "Pocket ID doesn't work right now. It said {status}."
                ));
            }
        };
        let body = || serde_json::to_value(wanted).expect("plain data");
        match &known {
            None => {
                let mut client = body();
                client["id"] = app.into();
                self.send("POST", "/api/admin/clients", Some(&client))?;
            }
            Some(known) if known.client != *wanted => {
                self.send("PATCH", &path, Some(&body()))?;
            }
            Some(_) => {}
        }
        let mut allowed = self.groups_of(who)?;
        allowed.sort();
        let mut there: Vec<_> = known
            .map(|known| known.allowed_user_groups.into_iter().map(|g| g.id))
            .into_iter()
            .flatten()
            .collect();
        there.sort();
        if there != allowed {
            let path = format!("{path}/allowed-user-groups");
            self.send("PUT", &path, Some(&json!({"userGroupIds": allowed})))?;
        }
        Ok(())
    }
    /// Gives the app this secret and no other, unless it still has the one named `held`. Tells
    /// what this one is named.
    pub fn give_secret(&self, app: &str, secret: &str, held: Option<&str>) -> Result<String> {
        let path = format!("/api/admin/clients/{app}/secrets");
        let there: Vec<Named> = self.get(&path)?;
        if let Some(held) = held
            && there.len() == 1
            && there[0].id == held
        {
            return Ok(held.into());
        }
        let made: Named =
            Self::read(&self.send("POST", &path, Some(&json!({"secret": secret})))?)?;
        for old in there {
            self.send("DELETE", &format!("{path}/{}", old.id), None)?;
        }
        Ok(made.id)
    }
    pub fn forget(&self, app: &str) -> Result {
        let path = format!("/api/admin/clients/{app}");
        if self.exists(&path)? {
            self.send("DELETE", &path, None)?;
        }
        Ok(())
    }
}
