//! A pretend HashiCorp Vault for the tests: one person, a few servers and a signing authority.
//! It answers the same addresses as the real one (checked against it by tools/real-vault.sh).

use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use russh::keys::ssh_key::certificate::{Builder, CertType};
use russh::keys::{PrivateKey, PublicKey};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::server::new_key;

pub const PASSWORD: &str = "senha-da-ana";

pub struct State {
    /// (folder and name, what is written there). None: this account may not read it.
    pub servers: Vec<(String, Option<Value>)>,
    pub tokens: Vec<String>,
    /// Users the signing role allows.
    pub users: Vec<String>,
    pub extensions: Vec<String>,
    pub versions: bool,
    pub lease: u64,
    /// "METHOD path" of every request, and what was asked to be signed.
    pub asked: Vec<String>,
    pub signed: Vec<Value>,
    pub renewed: usize,
}

pub struct TestVault {
    pub address: String,
    pub ca: PublicKey,
    pub state: Arc<Mutex<State>>,
}

pub async fn start() -> TestVault {
    let authority = new_key();
    let ca = authority.public_key().clone();
    let state = Arc::new(Mutex::new(State {
        servers: Vec::new(),
        tokens: Vec::new(),
        users: vec!["ana".into()],
        extensions: vec!["permit-pty".into()],
        versions: true,
        lease: 3600,
        asked: Vec::new(),
        signed: Vec::new(),
        renewed: 0,
    }));
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let (shared, authority) = (state.clone(), Arc::new(authority));
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let (state, authority) = (shared.clone(), authority.clone());
            tokio::spawn(async move {
                let Some((head, body)) = read(&mut socket).await else { return };
                let (status, body) = answer(&mut state.lock().unwrap(), &authority, &head, &body);
                let body = if body.is_null() { String::new() } else { body.to_string() };
                let reply = format!(
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                socket.write_all(reply.as_bytes()).await.ok();
                socket.shutdown().await.ok();
            });
        }
    });
    TestVault { address, ca, state }
}

async fn read(socket: &mut tokio::net::TcpStream) -> Option<(String, Value)> {
    let mut data = Vec::new();
    loop {
        let mut part = [0u8; 4096];
        let n = tokio::time::timeout(Duration::from_secs(5), socket.read(&mut part)).await.ok()?.ok()?;
        data.extend_from_slice(&part[..n]);
        let text = String::from_utf8_lossy(&data).into_owned();
        if let Some((head, body)) = text.split_once("\r\n\r\n") {
            let length = head
                .lines()
                .filter_map(|l| l.split_once(':'))
                .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
                .map_or(0, |(_, v)| v.trim().parse().unwrap());
            if body.len() >= length {
                return Some((head.to_owned(), serde_json::from_str(body).unwrap_or(Value::Null)));
            }
        }
        if n == 0 {
            return None;
        }
    }
}

fn unescape(path: &str) -> String {
    let (mut out, mut rest) = (Vec::new(), path.as_bytes());
    while let Some((b, after)) = rest.split_first() {
        let code = (*b == b'%').then(|| u8::from_str_radix(std::str::from_utf8(&after[..2]).unwrap(), 16).unwrap());
        out.push(code.unwrap_or(*b));
        rest = if code.is_some() { &after[2..] } else { after };
    }
    String::from_utf8(out).unwrap()
}

fn error(status: u16, text: &str) -> (u16, Value) {
    (status, json!({ "errors": [text] }))
}

impl State {
    fn enter(&mut self) -> (u16, Value) {
        let token = format!("hvs.{:x}", rand::random::<u64>());
        self.tokens.push(token.clone());
        let auth = json!({
            "client_token": token, "metadata": { "username": "ana" }, "lease_duration": self.lease, "renewable": true,
        });
        (200, json!({ "auth": auth }))
    }
}

fn answer(state: &mut State, authority: &PrivateKey, head: &str, body: &Value) -> (u16, Value) {
    let mut line = head.lines().next().unwrap().split(' ');
    let (method, target) = (line.next().unwrap(), line.next().unwrap());
    state.asked.push(format!("{method} {target}"));
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let path = unescape(path.strip_prefix("/v1/").unwrap_or(path));
    let path = path.as_str();
    match (method, path) {
        ("POST", "auth/userpass/login/ana" | "auth/ldap/login/ana") => {
            return if body["password"] == PASSWORD { state.enter() } else { error(400, "invalid username or password") };
        }
        ("POST", "auth/oidc/oidc/auth_url") => {
            let back = body["redirect_uri"].as_str().unwrap();
            let nonce = body["client_nonce"].as_str().unwrap();
            // The pretend sign-in page is the return address itself.
            return (200, json!({ "data": { "auth_url": format!("{back}?state={nonce}&code=codigo") } }));
        }
        ("GET", "auth/oidc/oidc/callback") => {
            let value = |n: &str| query.split('&').find_map(|p| p.strip_prefix(n)).unwrap_or("");
            let good = value("code=") == "codigo" && value("state=") == value("client_nonce=");
            return if good { state.enter() } else { error(400, "bad state") };
        }
        _ => {}
    }
    let token = head.lines().filter_map(|l| l.split_once(':')).find(|(k, _)| k.eq_ignore_ascii_case("x-vault-token"));
    let token = token.map(|(_, v)| v.trim().to_owned()).unwrap_or_default();
    if !state.tokens.contains(&token) {
        return error(403, "permission denied");
    }
    let (list, read) = if state.versions { ("secret/metadata", "secret/data") } else { ("secret", "secret") };
    match (method, path) {
        ("GET", "auth/token/lookup-self") => {
            (200, json!({ "data": { "ttl": state.lease, "renewable": true, "display_name": "token-ana" } }))
        }
        ("POST", "auth/token/renew-self") => {
            state.renewed += 1;
            (200, json!({ "auth": { "lease_duration": state.lease, "renewable": true } }))
        }
        ("POST", "auth/token/revoke-self") => {
            state.tokens.retain(|t| *t != token);
            (204, Value::Null)
        }
        ("GET", p) if p.starts_with("sys/internal/ui/mounts/secret") => {
            let version = if state.versions { "2" } else { "1" };
            (200, json!({ "data": { "path": "secret/", "type": "kv", "options": { "version": version } } }))
        }
        ("GET", p) if query == "list=true" => {
            let Some(folder) = p.strip_prefix(list) else { return error(403, "permission denied") };
            let folder = format!("{}/", folder.trim_matches('/'));
            let mut keys: Vec<String> = state
                .servers
                .iter()
                .filter_map(|(n, _)| n.strip_prefix(&folder))
                .map(|rest| rest.split_once('/').map_or(rest.to_owned(), |(f, _)| format!("{f}/")))
                .collect();
            keys.sort();
            keys.dedup();
            if keys.is_empty() { (404, json!({ "errors": [] })) } else { (200, json!({ "data": { "keys": keys } })) }
        }
        ("GET", p) => match p.strip_prefix(read).map(|p| p.trim_matches('/')) {
            Some(name) => match state.servers.iter().find(|(n, _)| n == name) {
                Some((_, Some(data))) if state.versions => (200, json!({ "data": { "data": data } })),
                Some((_, Some(data))) => (200, json!({ "data": data })),
                Some((_, None)) => error(403, "permission denied"),
                None => (404, json!({ "errors": [] })),
            },
            None => error(403, "permission denied"),
        },
        ("POST", "ssh-client-signer/sign/mao-sshclient") => {
            state.signed.push(body.clone());
            let user = body["valid_principals"].as_str().unwrap();
            if !state.users.iter().any(|u| u == user) {
                return error(400, &format!("{user} is not a valid value for valid_principals"));
            }
            let key = PublicKey::from_openssh(body["public_key"].as_str().unwrap()).unwrap();
            let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
            let nonce: [u8; 16] = rand::random();
            let mut cert = Builder::new(nonce, key.key_data().clone(), now - 30, now + 300).unwrap();
            cert.cert_type(CertType::User).unwrap().key_id("vault-ana").unwrap().valid_principal(user).unwrap();
            for e in &state.extensions {
                cert.extension(e, "").unwrap();
            }
            let cert = cert.sign(authority).unwrap().to_openssh().unwrap();
            (200, json!({ "data": { "serial_number": "1", "signed_key": format!("{cert}\n") } }))
        }
        _ => error(403, "permission denied"),
    }
}
