//! A pretend Pocket ID. It keeps people and apps, and signs someone in, the way the real one does
//! for as much of it as Trine uses. A link for a passkey gives one without asking for a device.
use super::escape;
use data_encoding::{BASE64URL_NOPAD, HEXLOWER};
use percent_encoding::{NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

#[derive(Serialize, Deserialize, Default, Clone)]
pub(super) struct Household {
    /// Every id is one of these.
    made: u64,
    users: Vec<Value>,
    groups: Vec<Value>,
    /// The word each group puts in an identity, by its id.
    words: BTreeMap<String, Value>,
    clients: BTreeMap<String, Value>,
    secrets: BTreeMap<String, Vec<(String, String)>>,
    passkeys: Vec<String>,
    /// Which app each person signed in to.
    used: Vec<(String, String)>,
    links: BTreeMap<String, String>,
    sessions: BTreeMap<String, String>,
    codes: BTreeMap<String, Code>,
}
#[derive(Serialize, Deserialize, Clone)]
struct Code {
    user: String,
    client: String,
    back: String,
    nonce: Option<String>,
    challenge: Option<String>,
}
pub(super) struct Asked<'a> {
    pub method: &'a str,
    pub target: &'a str,
    pub cookie: Option<&'a str>,
    /// It comes with the key that Trine has.
    pub trusted: bool,
    pub body: &'a [u8],
}
pub(super) struct Said {
    pub status: &'static str,
    /// Whole lines.
    pub headers: String,
    pub body: String,
}

fn json(status: &'static str, body: &Value) -> Said {
    Said {
        status,
        headers: "Content-Type: application/json\r\n".into(),
        body: body.to_string(),
    }
}
fn refuse(status: &'static str, why: &str) -> Said {
    json(status, &json!({ "detail": why }))
}
fn page(title: &str, body: &str) -> Said {
    Said {
        status: "200 OK",
        headers: "Content-Type: text/html; charset=utf-8\r\n".into(),
        body: format!(
            "<!doctype html>\n<html lang=\"en\">\n<meta charset=\"utf-8\">\n<meta name=\"viewport\" content=\"width=device-width\">\n<title>{title}</title>\n<style>:root {{ color-scheme: light dark }} body {{ margin: 0; min-height: 100vh; display: grid; place-items: center; font: 16px/1.5 system-ui, sans-serif }} main {{ max-width: 26rem; padding: 2rem }} h1 {{ font-size: 1.5rem }} a {{ display: block; padding: .6rem 0 }} small {{ opacity: .65 }}</style>\n<main><h1>{title}</h1>{body}<p><small>This page stands in for Pocket ID. In <code>trine dev</code> nobody needs a passkey.</small></p></main>\n</html>\n"
        ),
    }
}
fn lead(to: &str) -> Said {
    Said {
        status: "302 Found",
        headers: format!("Location: {to}\r\n"),
        body: String::new(),
    }
}
fn list(of: impl IntoIterator<Item = Value>) -> Said {
    let data: Vec<Value> = of.into_iter().collect();
    json(
        "200 OK",
        &json!({"data": data, "pagination": {"totalPages": 1}}),
    )
}
fn fields(text: &str) -> BTreeMap<String, String> {
    let plain = |text: &str| {
        let text = text.replace('+', " ");
        percent_decode_str(&text).decode_utf8_lossy().into_owned()
    };
    let pairs = text.split('&').filter_map(|pair| pair.split_once('='));
    pairs
        .map(|(name, value)| (plain(name), plain(value)))
        .collect()
}
fn encoded(text: &str) -> String {
    utf8_percent_encode(text, NON_ALPHANUMERIC).to_string()
}
fn random() -> String {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).expect("the system gives random bytes");
    HEXLOWER.encode(&bytes)
}
fn text<'a>(value: &'a Value, name: &str) -> &'a str {
    value[name].as_str().unwrap_or_default()
}

impl Household {
    pub fn answer(&mut self, asked: &Asked) -> Said {
        let (path, query) = asked.target.split_once('?').unwrap_or((asked.target, ""));
        let steps: Vec<&str> = path.trim_matches('/').split('/').collect();
        match (asked.method, steps.as_slice()) {
            ("GET", ["healthz"]) => json("204 No Content", &Value::Null),
            ("GET", ["api", "signup", "setup"]) if self.users.is_empty() => {
                json("204 No Content", &Value::Null)
            }
            (_, ["api", "admin", ..]) if !asked.trusted => {
                refuse("401 Unauthorized", "You are not signed in")
            }
            (method, ["api", "admin", rest @ ..]) => {
                let body = serde_json::from_slice(asked.body).unwrap_or_default();
                self.administer(method, rest, body)
            }
            ("POST", ["api", "oidc", "token"]) => {
                self.token(&fields(&String::from_utf8_lossy(asked.body)))
            }
            // The same as a link, without a page and without a passkey.
            ("POST", ["api", "one-time-access-token"]) => {
                let body: Value = serde_json::from_slice(asked.body).unwrap_or_default();
                let Some(user) = self.links.remove(text(&body, "token")) else {
                    return refuse("401 Unauthorized", "Token is invalid or expired");
                };
                let mut said = json("204 No Content", &Value::Null);
                said.headers += &self.begin(&user);
                said
            }
            ("GET", ["authorize"]) => self.authorize(query, asked.cookie),
            ("GET", ["lc", token]) => self.enter(token),
            ("GET", ["as", name]) => self.enter_as(name, &fields(query)),
            ("GET", [""]) => match self.who(asked.cookie) {
                Some(user) => {
                    let name = escape(text(&user, "displayName"));
                    page(&format!("Hello, {name}"), "<p>You are signed in.</p>")
                }
                None => page("Sign in", "<p>Open an app to sign in to it.</p>"),
            },
            _ => refuse("404 Not Found", "There is nothing here"),
        }
    }
    fn id(&mut self) -> String {
        self.made += 1;
        format!("{:08}-0000-4000-8000-000000000000", self.made)
    }
    fn with_groups(&self, user: &Value) -> Value {
        let mut user = user.clone();
        let mine = |group: &&Value| {
            let ids = user["userGroupIds"].as_array();
            ids.is_some_and(|ids| ids.contains(&group["id"]))
        };
        let groups: Vec<_> = self.groups.iter().filter(mine).cloned().collect();
        user["userGroups"] = groups.into();
        user
    }
    fn administer(&mut self, method: &str, steps: &[&str], body: Value) -> Said {
        let missing = || refuse("404 Not Found", "record not found");
        match (method, steps) {
            ("GET", ["users"]) => list(self.users.iter().map(|user| self.with_groups(user))),
            ("POST", ["users"]) => {
                let same = |user: &Value| {
                    text(user, "username") == text(&body, "username")
                        || text(user, "email") == text(&body, "email")
                };
                if self.users.iter().any(same) {
                    return refuse("409 Conflict", "User already exists");
                }
                let mut user = body;
                user["id"] = self.id().into();
                self.users.push(user.clone());
                json("201 Created", &self.with_groups(&user))
            }
            (_, ["users", id, rest @ ..]) => {
                let id = (*id).to_owned();
                let Some(at) = self.users.iter().position(|user| user["id"] == id.as_str()) else {
                    return missing();
                };
                match (method, rest) {
                    ("DELETE", []) => {
                        self.users.remove(at);
                        self.sessions.retain(|_, user| *user != id);
                        self.links.retain(|_, user| *user != id);
                        json("204 No Content", &Value::Null)
                    }
                    ("PUT", ["user-groups"]) => {
                        self.users[at]["userGroupIds"] = body["userGroupIds"].clone();
                        json("200 OK", &self.with_groups(&self.users[at]))
                    }
                    ("GET", ["webauthn-credentials"]) => {
                        let has = self.passkeys.contains(&id);
                        let keys: Vec<_> = has.then(|| json!({"id": "1"})).into_iter().collect();
                        json("200 OK", &keys.into())
                    }
                    ("GET", ["authorized-clients"]) => {
                        let used = self.used.iter().filter(|(user, _)| *user == id);
                        list(used.map(|(_, app)| json!({"client": {"id": app}})))
                    }
                    ("POST", ["one-time-access-token"]) => {
                        let token = random();
                        self.links.insert(token.clone(), id);
                        json("201 Created", &json!({ "token": token }))
                    }
                    _ => missing(),
                }
            }
            ("GET", ["user-groups"]) => list(self.groups.clone()),
            ("POST", ["user-groups"]) => {
                let mut group = body;
                group["id"] = self.id().into();
                self.groups.push(group.clone());
                json("201 Created", &group)
            }
            ("PUT", ["custom-claims", "user-group", id]) => {
                self.words.insert((*id).into(), body[0].clone());
                json("200 OK", &body)
            }
            ("POST", ["clients"]) => {
                let app = text(&body, "id").to_owned();
                self.clients.insert(app, body.clone());
                json("201 Created", &body)
            }
            (_, ["clients", app, rest @ ..]) => {
                let app = (*app).to_owned();
                let Some(client) = self.clients.get_mut(&app) else {
                    return missing();
                };
                let secrets = self.secrets.entry(app.clone()).or_default();
                match (method, rest) {
                    ("GET", []) => json("200 OK", client),
                    ("PATCH", []) => {
                        for (name, value) in body.as_object().into_iter().flatten() {
                            client[name] = value.clone();
                        }
                        json("200 OK", client)
                    }
                    ("DELETE", []) => {
                        self.clients.remove(&app);
                        self.secrets.remove(&app);
                        self.used.retain(|(_, used)| *used != app);
                        json("204 No Content", &Value::Null)
                    }
                    ("PUT", ["allowed-user-groups"]) => {
                        let allowed = body["userGroupIds"].as_array().cloned();
                        let allowed = allowed.unwrap_or_default();
                        let groups = self.groups.iter().filter(|g| allowed.contains(&g["id"]));
                        client["allowedUserGroups"] = groups.cloned().collect();
                        json("200 OK", client)
                    }
                    ("GET", ["secrets"]) => {
                        let ids = secrets.iter().map(|(id, _)| json!({ "id": id }));
                        json("200 OK", &ids.collect())
                    }
                    ("POST", ["secrets"]) => {
                        let id = random();
                        secrets.push((id.clone(), text(&body, "secret").into()));
                        json("201 Created", &json!({ "id": id }))
                    }
                    ("DELETE", ["secrets", old]) => {
                        secrets.retain(|(id, _)| id != old);
                        json("204 No Content", &Value::Null)
                    }
                    _ => missing(),
                }
            }
            _ => missing(),
        }
    }

    // What a browser sees.

    fn who(&self, cookie: Option<&str>) -> Option<Value> {
        let mut pairs = cookie?
            .split(';')
            .filter_map(|pair| pair.trim().split_once('='));
        let (_, session) = pairs.find(|(name, _)| *name == "session")?;
        let id = self.sessions.get(session)?;
        let mut users = self.users.iter();
        let user = users.find(|user| user["id"] == id.as_str())?;
        Some(self.with_groups(user))
    }
    fn begin(&mut self, user: &str) -> String {
        let session = random();
        self.sessions.insert(session.clone(), user.into());
        format!("Set-Cookie: session={session}; Path=/; HttpOnly; SameSite=Lax; Max-Age=604800\r\n")
    }
    fn enter(&mut self, token: &str) -> Said {
        let Some(user) = self.links.remove(token) else {
            return page("This link was used already", "<p>Ask for a new one.</p>");
        };
        if !self.passkeys.contains(&user) {
            self.passkeys.push(user.clone());
        }
        let cookie = self.begin(&user);
        let mut said = page(
            "You are signed in",
            "<p>This device is yours from now on.</p>",
        );
        said.headers += &cookie;
        said
    }
    /// Someone picks who they are.
    fn enter_as(&mut self, name: &str, asked: &BTreeMap<String, String>) -> Said {
        let user = self.users.iter().find(|user| {
            let id = text(user, "id").to_owned();
            text(user, "username") == name && self.passkeys.contains(&id)
        });
        let Some(id) = user.map(|user| text(user, "id").to_owned()) else {
            return page("Sign in", "<p>They have no passkey.</p>");
        };
        let query = asked.get("to").map_or("", String::as_str);
        let mut said = lead(&format!("/authorize?{query}"));
        said.headers += &self.begin(&id);
        said
    }
    fn authorize(&mut self, query: &str, cookie: Option<&str>) -> Said {
        let asked = fields(query);
        let given = |name: &str| asked.get(name).map_or("", String::as_str);
        let Some(client) = self.clients.get(given("client_id")).cloned() else {
            return page("Unknown app", "<p>Pocket ID doesn't know this app.</p>");
        };
        let back = given("redirect_uri");
        let callbacks = client["callbackURLs"].as_array();
        if !callbacks.is_some_and(|urls| urls.contains(&back.into())) {
            return page("Wrong address", "<p>This app may not be sent there.</p>");
        }
        let pkce = client["pkceEnabled"].as_bool().unwrap_or(false);
        if pkce && given("code_challenge_method") != "S256" {
            return page("Wrong request", "<p>The app has to use PKCE.</p>");
        }
        let title = escape(text(&client, "name"));
        let Some(user) = self.who(cookie) else {
            let to = encoded(query);
            let mut choices = String::new();
            for user in &self.users {
                let id = text(user, "id").to_owned();
                if self.passkeys.contains(&id) {
                    let (name, shown) = (text(user, "username"), text(user, "displayName"));
                    choices += &format!("<a href=\"/as/{name}?to={to}\">{}</a>", escape(shown));
                }
            }
            if choices.is_empty() {
                choices = "<p>Nobody has a passkey yet.</p>".into();
            }
            return page(&format!("Sign in to {title}"), &choices);
        };
        let allowed = client["allowedUserGroups"].as_array();
        let allowed = allowed.map_or(&[][..], Vec::as_slice);
        let mut groups = user["userGroups"].as_array().into_iter().flatten();
        if !groups.any(|group| allowed.contains(group)) {
            return page(&format!("You can't open {title}"), "<p>Ask an admin.</p>");
        }
        let (code, user) = (random(), text(&user, "id").to_owned());
        let used = (user.clone(), given("client_id").to_owned());
        if !self.used.contains(&used) {
            self.used.push(used);
        }
        let asked_for = |name: &str| asked.get(name).cloned();
        let made = Code {
            user,
            client: given("client_id").into(),
            back: back.into(),
            nonce: asked_for("nonce"),
            challenge: asked_for("code_challenge"),
        };
        self.codes.insert(code.clone(), made);
        lead(&format!(
            "{back}?code={code}&state={}",
            encoded(given("state"))
        ))
    }
    fn token(&mut self, asked: &BTreeMap<String, String>) -> Said {
        let given = |name: &str| asked.get(name).map_or("", String::as_str);
        let no = || refuse("400 Bad Request", "Invalid code");
        let app = given("client_id");
        let public = |client: &Value| client["isPublic"] == true;
        let held = self.secrets.get(app).into_iter().flatten();
        if !self.clients.get(app).is_some_and(public)
            && !held
                .into_iter()
                .any(|(_, secret)| secret == given("client_secret"))
        {
            return refuse("401 Unauthorized", "Invalid client secret");
        }
        let Some(code) = self.codes.remove(given("code")) else {
            return no();
        };
        let verifier = BASE64URL_NOPAD.encode(&Sha256::digest(given("code_verifier")));
        let proved = code.challenge.is_none_or(|challenge| challenge == verifier);
        if code.client != given("client_id") || code.back != given("redirect_uri") || !proved {
            return no();
        }
        let known = |user: &&Value| user["id"] == code.user.as_str();
        let Some(user) = self.users.iter().find(known).map(|u| self.with_groups(u)) else {
            return no();
        };
        let mut claims = json!({
            "sub": code.user, "aud": [code.client], "nonce": code.nonce,
            "name": user["displayName"], "preferred_username": user["username"],
        });
        for group in user["userGroups"].as_array().into_iter().flatten() {
            if let Some(word) = self.words.get(text(group, "id")) {
                claims[text(word, "key")] = word["value"].clone();
            }
        }
        let part = |value: &Value| BASE64URL_NOPAD.encode(value.to_string().as_bytes());
        let token = format!(
            "{}.{}.pretended",
            part(&json!({"alg": "RS256"})),
            part(&claims)
        );
        json(
            "200 OK",
            &json!({"id_token": token, "access_token": "pretended", "token_type": "Bearer"}),
        )
    }
}
