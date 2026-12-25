//! The company's HashiCorp Vault: the person signs in with their own account, sees the servers
//! that account may use and connects with a throwaway key the Vault signs for a few minutes.
//! No server key ever reaches this computer, and the Vault's token lives only in memory.
//!
//! Calls here block; `off_thread` runs them without holding up the terminals.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context as _, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use ureq::tls::{Certificate, RootCerts, TlsConfig, TlsProvider};
use zeroize::Zeroizing;

use crate::vault::Bookmark;

const TIMEOUT: Duration = Duration::from_secs(15);
const MAX_ANSWER: u64 = 8 * 1024 * 1024;
/// Folders inside folders, and servers in all of them, that one list may have.
const MAX_DEPTH: usize = 6;
const MAX_SERVERS: usize = 5_000;
/// Where the browser returns after signing in: the address the Vault's own program uses.
const OIDC_PORT: u16 = 8250;
const OIDC_WAIT: Duration = Duration::from_secs(180);
/// Marks the numbers of company servers, so they never meet those of saved sessions.
const COMPANY_ID: u64 = 1 << 63;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Method {
    #[default]
    Userpass,
    Ldap,
    /// Single sign-on in the browser.
    Oidc,
    Token,
}

impl Method {
    /// Always in Portuguese; the screen should use `all()`, which follows the language.
    /// Every method with its label in the language in use.
    pub fn all() -> [(Self, &'static str); 4] {
        [Self::Userpass, Self::Ldap, Self::Oidc, Self::Token].map(|m| (m, m.label()))
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Userpass => tr!("Usuário e senha do Vault", "Vault username and password"),
            Self::Ldap => tr!("Conta da rede (LDAP)", "Network account (LDAP)"),
            Self::Oidc => tr!("Navegador (login único)", "Browser (single sign-on)"),
            Self::Token => "Token",
        }
    }

    /// Where each kind of sign-in usually is.
    pub fn usual_mount(self) -> &'static str {
        match self {
            Self::Userpass => "userpass",
            Self::Ldap => "ldap",
            Self::Oidc => "oidc",
            Self::Token => "",
        }
    }
}

/// How to reach the company's Vault. Nothing here is secret; it is kept in the local vault anyway.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub address: String,
    pub namespace: String,
    pub method: Method,
    /// Empty: the usual place of the chosen method.
    pub mount: String,
    pub user: String,
    pub oidc_role: String,
    /// The folder of secrets with one server in each.
    pub servers: String,
    pub ssh_mount: String,
    pub ssh_role: String,
    /// The company's own certificate authority (PEM), when the computer doesn't know it.
    pub ca: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            address: String::new(),
            namespace: String::new(),
            method: Method::default(),
            mount: String::new(),
            user: String::new(),
            oidc_role: String::new(),
            servers: "secret/mao-sshclient".into(),
            ssh_mount: "ssh-client-signer".into(),
            ssh_role: "mao-sshclient".into(),
            ca: String::new(),
        }
    }
}

impl Config {
    pub fn ready(&self) -> bool {
        !self.address.is_empty()
    }

    /// Every vault keeps this configuration, even one whose Vault was never set up, so a vault
    /// made when the program was called Rusty SSH holds the defaults of then. Never set up: they
    /// become today's. Set up: they stay, because the company's Vault may use them.
    pub fn forget_old_defaults(&mut self) {
        if self.ready() {
            return;
        }
        let usual = Self::default();
        if self.servers == "secret/rusty-ssh" {
            self.servers = usual.servers;
        }
        if self.ssh_role == "rusty-ssh" {
            self.ssh_role = usual.ssh_role;
        }
    }

    fn login_mount(&self) -> &str {
        let mount = self.mount.trim().trim_matches('/');
        if mount.is_empty() { self.method.usual_mount() } else { mount }
    }

    /// Tidies what was typed, or says what is missing.
    pub fn check(&self) -> Result<Self, String> {
        let mut c = self.clone();
        c.address = tidy_address(&self.address)?;
        c.user = self.user.trim().to_owned();
        c.namespace = self.namespace.trim().trim_matches('/').to_owned();
        c.mount = self.mount.trim().trim_matches('/').to_owned();
        c.oidc_role = self.oidc_role.trim().to_owned();
        let usual = Self::default();
        for (value, usual) in [
            (&mut c.servers, usual.servers),
            (&mut c.ssh_mount, usual.ssh_mount),
            (&mut c.ssh_role, usual.ssh_role),
        ] {
            *value = value.trim().trim_matches('/').to_owned();
            if value.is_empty() {
                *value = usual;
            }
        }
        if matches!(c.method, Method::Userpass | Method::Ldap) && c.user.is_empty() {
            return Err(tr!("Preencha o seu usuário.", "Fill in your username.").into());
        }
        Ok(c)
    }
}

/// "vault.empresa:8200/ui/…", as copied from a browser, becomes "https://vault.empresa:8200".
fn tidy_address(text: &str) -> Result<String, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err(tr!("Preencha o endereço do Vault.", "Fill in the Vault address.").into());
    }
    let (scheme, rest) = text.split_once("://").unwrap_or(("https", text));
    let scheme = scheme.to_lowercase();
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    let path = path.split(['?', '#']).next().unwrap_or("").trim_end_matches('/');
    let strange = |c: char| c.is_whitespace() || c.is_control() || "@?#\\".contains(c);
    if !["http", "https"].contains(&scheme.as_str()) || host.is_empty() || host.contains(strange) || path.contains(strange) {
        return Err(tr!(
            "O endereço do Vault é algo como https://vault.empresa:8200",
            "The Vault address looks like https://vault.company:8200"
        )
        .into());
    }
    let screen = path == "ui" || path.starts_with("ui/");
    let path = if path.is_empty() || screen { String::new() } else { format!("/{path}") };
    Ok(format!("{scheme}://{host}{path}"))
}

/// The sign-in ran out or was withdrawn: the person has to sign in again.
#[derive(Debug)]
struct Expired;

impl std::fmt::Display for Expired {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(tr!(
            "a sua entrada no Vault da empresa venceu; entre de novo",
            "your sign-in to the company's Vault has expired; sign in again"
        ))
    }
}

impl std::error::Error for Expired {}

/// Escapes each part of a path, keeping the slashes.
fn encode(path: &str) -> String {
    let mut out = String::new();
    for b in path.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~/".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// One part of a path: a slash inside it isn't a separator.
fn encode_part(part: &str) -> String {
    encode(part).replace('/', "%2F")
}

struct Http {
    agent: ureq::Agent,
    base: String,
    namespace: String,
}

struct Answer {
    status: u16,
    body: Value,
}

impl Answer {
    fn why(&self) -> String {
        let errors = self.body["errors"].as_array().map(Vec::as_slice).unwrap_or_default();
        let text = errors.iter().filter_map(Value::as_str).collect::<Vec<_>>().join("; ");
        // The Vault wraps its reasons in several lines.
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        text.chars().filter(|c| !c.is_control()).take(300).collect()
    }

    fn ok(self) -> Result<Value> {
        let why = self.why();
        match self.status {
            200..=299 => Ok(self.body),
            503 => bail!(tr!("o Vault da empresa está lacrado ou em manutenção", "the company's Vault is sealed or under maintenance")),
            status if why.is_empty() => bail!("{}", trf!("o Vault respondeu com o erro {status}", "the Vault answered with error {status}")),
            _ => bail!("{}", trf!("o Vault respondeu: {why}", "the Vault answered: {why}")),
        }
    }
}

impl Http {
    fn new(config: &Config) -> Result<Self> {
        let roots = if config.ca.trim().is_empty() {
            RootCerts::PlatformVerifier
        } else {
            let certs = read_ca(&config.ca).map_err(|e| anyhow!(e))?;
            RootCerts::from(certs)
        };
        let tls = TlsConfig::builder()
            .provider(TlsProvider::Rustls)
            .root_certs(roots)
            .unversioned_rustls_crypto_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
            .build();
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(TIMEOUT))
            // The token must not follow a redirect to somewhere else.
            .max_redirects(0)
            .max_redirects_will_error(false)
            .http_status_as_error(false)
            .tls_config(tls)
            .build()
            .new_agent();
        Ok(Self { agent, base: config.address.clone(), namespace: config.namespace.clone() })
    }

    /// `path` is already escaped. With a body it's a POST.
    fn call(&self, path: &str, token: Option<&str>, body: Option<Value>) -> Result<Answer> {
        let url = format!("{}/v1/{path}", self.base);
        let mut headers = vec![("X-Vault-Request", "true")];
        headers.extend(token.map(|t| ("X-Vault-Token", t)));
        if !self.namespace.is_empty() {
            headers.push(("X-Vault-Namespace", &self.namespace));
        }
        let sent = match body {
            Some(body) => {
                headers.iter().fold(self.agent.post(&url), |r, (k, v)| r.header(*k, *v)).send_json(body)
            }
            None => headers.iter().fold(self.agent.get(&url), |r, (k, v)| r.header(*k, *v)).call(),
        };
        let mut reply = sent.map_err(|e| anyhow!(unreachable(&e)))?;
        let status = reply.status().as_u16();
        if (300..400).contains(&status) {
            let to = reply.headers().get("location").and_then(|l| l.to_str().ok()).unwrap_or(tr!("outro endereço", "another address"));
            let to = to.split("/v1/").next().unwrap_or(to);
            bail!("{}", trf!("o Vault pediu para usar outro endereço: {to}", "the Vault asked to use another address: {to}"));
        }
        let text = reply.body_mut().with_config().limit(MAX_ANSWER).read_to_string();
        let text = Zeroizing::new(text.map_err(|e| anyhow!(unreachable(&e)))?);
        let body = if text.trim().is_empty() { Value::Null } else { serde_json::from_str(&text).unwrap_or(Value::Null) };
        if body.is_null() && status == 200 {
            bail!(tr!("nesse endereço não há um HashiCorp Vault", "there is no HashiCorp Vault at that address"));
        }
        Ok(Answer { status, body })
    }
}

/// Why the Vault couldn't be reached, in words that help.
fn unreachable(e: &ureq::Error) -> String {
    let text = e.to_string();
    let lower = text.to_lowercase();
    match e {
        ureq::Error::HostNotFound => {
            tr!("o endereço do Vault não foi encontrado na rede", "the Vault address was not found on the network").into()
        }
        ureq::Error::Timeout(_) => {
            trf!("o Vault não respondeu em {} segundos", "the Vault did not answer within {} seconds", TIMEOUT.as_secs())
        }
        _ if lower.contains("certificate") => trf!(
            "este computador não confia no certificado do Vault; escolha o certificado da empresa na configuração ({text})",
            "this computer does not trust the Vault's certificate; choose the company's certificate in the settings ({text})"
        ),
        ureq::Error::Io(e) if e.kind() == std::io::ErrorKind::ConnectionRefused => {
            tr!("não há um Vault respondendo nesse endereço e porta", "no Vault is answering at that address and port").into()
        }
        _ => trf!("não foi possível falar com o Vault: {text}", "could not talk to the Vault: {text}"),
    }
}

/// The certificates in a PEM file.
fn read_ca(text: &str) -> Result<Vec<Certificate<'static>>, String> {
    let mut certs = Vec::new();
    for item in ureq::tls::parse_pem(text.as_bytes()) {
        if let Ok(ureq::tls::PemItem::Certificate(c)) = item {
            certs.push(c);
        }
    }
    if certs.is_empty() {
        return Err(tr!("Esse arquivo não tem um certificado no formato PEM.", "That file has no certificate in PEM format.").into());
    }
    Ok(certs)
}

pub fn check_ca(text: &str) -> Result<(), String> {
    read_ca(text).map(drop)
}

struct Lease {
    /// None: it never runs out.
    until: Option<Instant>,
    renew_at: Option<Instant>,
}

impl Lease {
    fn new(auth: &Value) -> Self {
        let seconds = auth["lease_duration"].as_u64().unwrap_or(0);
        let from_now = |s| Instant::now().checked_add(Duration::from_secs(s));
        let renewable = auth["renewable"].as_bool().unwrap_or(false);
        Self {
            until: if seconds == 0 { None } else { from_now(seconds) },
            renew_at: if seconds == 0 || !renewable { None } else { from_now(seconds / 2) },
        }
    }
}

struct Inner {
    http: Http,
    config: Config,
    token: Zeroizing<String>,
    /// This program asked for the token, so it gives it back. A pasted token isn't ours to end.
    ours: bool,
    who: String,
    lease: Mutex<Lease>,
    expired: AtomicBool,
}

/// A person signed in to the company's Vault.
#[derive(Clone)]
pub struct Session(Arc<Inner>);

/// Signs in with a password or token. The browser way is `sign_in_with_browser`.
pub fn sign_in(config: &Config, secret: &str) -> Result<Session> {
    let http = Http::new(config)?;
    let mount = encode(config.login_mount());
    match config.method {
        Method::Userpass | Method::Ldap => {
            let path = format!("auth/{mount}/login/{}", encode_part(&config.user));
            let answer = http.call(&path, None, Some(json!({ "password": secret })))?;
            if let 400 | 403 = answer.status {
                let why = answer.why().to_lowercase();
                if why.contains("no handler") || why.contains("unsupported path") {
                    bail!(
                        "{}",
                        trf!(
                            "o Vault não tem esse jeito de entrar em “{}”",
                            "the Vault has no such sign-in method at “{}”",
                            config.login_mount()
                        )
                    );
                }
                // What the Vault also says when the sign-in is kept somewhere else.
                if answer.status == 403 {
                    let place = config.login_mount();
                    bail!(
                        "{}",
                        trf!(
                            "o Vault recusou a entrada; confira o usuário, a senha e o caminho do login (“{place}”)",
                            "the Vault refused the sign-in; check the username, the password and the login path (“{place}”)"
                        )
                    );
                }
                if why.contains("invalid") || why.contains("password") || why.contains("ldap") {
                    bail!(tr!("o Vault não aceitou o usuário ou a senha", "the Vault did not accept the username or password"));
                }
            }
            let body = answer.ok()?;
            Session::begin(http, config, &body["auth"])
        }
        Method::Token => {
            let token = Zeroizing::new(secret.trim().to_owned());
            if token.is_empty() || !token.chars().all(|c| c.is_ascii_graphic()) {
                bail!(tr!("esse token não é válido", "that token is not valid"));
            }
            let answer = http.call("auth/token/lookup-self", Some(&token), None)?;
            if answer.status == 403 {
                bail!(tr!("o Vault não aceitou esse token", "the Vault did not accept that token"));
            }
            let data = &answer.ok()?["data"];
            let auth = json!({ "lease_duration": data["ttl"], "renewable": data["renewable"] });
            let who = data["display_name"].as_str().unwrap_or("token").to_owned();
            Ok(Session::new(http, config, token, false, who, &auth))
        }
        Method::Oidc => bail!(tr!("esse jeito de entrar usa o navegador", "this sign-in method uses the browser")),
    }
}

/// Signs in on the company's own page. `open` shows an address in the browser.
pub async fn sign_in_with_browser(config: Config, open: impl FnOnce(&str) -> Result<()>) -> Result<Session> {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", OIDC_PORT))
        .await
        .with_context(|| {
            trf!(
                "a porta {OIDC_PORT} deste computador, por onde o navegador responde, está ocupada",
                "port {OIDC_PORT} on this computer, where the browser answers, is in use"
            )
        })?;
    let nonce = Zeroizing::new(format!("{:032x}", rand::random::<u128>()));
    let mount = encode(config.login_mount());
    let (http, address) = {
        let (config, nonce, mount) = (config.clone(), nonce.clone(), mount.clone());
        off_thread(move || {
            let http = Http::new(&config)?;
            let ask = json!({
                "role": config.oidc_role,
                "redirect_uri": format!("http://localhost:{OIDC_PORT}/oidc/callback"),
                "client_nonce": nonce.as_str(),
            });
            let body = http.call(&format!("auth/{mount}/oidc/auth_url"), None, Some(ask))?.ok()?;
            Ok((http, body["data"]["auth_url"].as_str().unwrap_or_default().to_owned()))
        })
        .await?
    };
    if address.is_empty() {
        bail!(
            "{}",
            trf!(
                "o Vault não permite o endereço de retorno http://localhost:{OIDC_PORT}/oidc/callback nessa função",
                "the Vault does not allow the return address http://localhost:{OIDC_PORT}/oidc/callback for that role"
            )
        );
    }
    if !(address.starts_with("https://") || address.starts_with("http://")) {
        bail!(tr!("o Vault mandou uma página de entrada inválida", "the Vault sent an invalid sign-in page"));
    }
    open(&address)?;

    let wait = async {
        loop {
            let (mut socket, _) = listener.accept().await?;
            let mut request = Vec::new();
            let read = async {
                let mut part = [0u8; 2048];
                while !request.windows(2).any(|w| w == b"\r\n") && request.len() < 16 * 1024 {
                    match socket.read(&mut part).await {
                        Ok(n) if n > 0 => request.extend_from_slice(&part[..n]),
                        _ => break,
                    }
                }
            };
            // A connection that says nothing must not hold up the real answer.
            tokio::time::timeout(Duration::from_secs(5), read).await.ok();
            let answer = callback(&String::from_utf8_lossy(&request));
            let (status, text) = match &answer {
                Some(Ok(_)) => (
                    "200 OK",
                    tr!(
                        "Pronto. Pode fechar esta página e voltar ao MAO-SSHClient.",
                        "Done. You can close this page and go back to MAO-SSHClient."
                    ),
                ),
                Some(Err(_)) => (
                    "400 Bad Request",
                    tr!("A entrada foi recusada. Volte ao MAO-SSHClient.", "The sign-in was refused. Go back to MAO-SSHClient."),
                ),
                None => ("404 Not Found", ""),
            };
            let page = format!(
                "HTTP/1.1 {status}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\n\
                 Cache-Control: no-store\r\nConnection: close\r\n\r\n{text}",
                text.len()
            );
            socket.write_all(page.as_bytes()).await.ok();
            socket.shutdown().await.ok();
            if let Some(answer) = answer {
                return answer;
            }
        }
    };
    let query = tokio::time::timeout(OIDC_WAIT, wait).await.map_err(|_| anyhow!(tr!("a entrada no navegador demorou demais", "the sign-in in the browser took too long")))??;
    off_thread(move || {
        let path = format!("auth/{mount}/oidc/callback?{}&client_nonce={}", query.as_str(), nonce.as_str());
        let body = http.call(&path, None, None)?.ok()?;
        Session::begin(http, &config, &body["auth"])
    })
    .await
}

/// Reads "GET /oidc/callback?state=…&code=… HTTP/1.1". None: some other page was asked for.
fn callback(request: &str) -> Option<Result<Zeroizing<String>>> {
    let target = request.lines().next()?.strip_prefix("GET ")?.split(' ').next()?;
    let (path, query) = target.split_once('?')?;
    if path != "/oidc/callback" {
        return None;
    }
    let value = |name: &str| {
        let found = query.split('&').find_map(|p| p.strip_prefix(name)?.strip_prefix('='))?;
        // Passed on as it came, still escaped.
        found.bytes().all(|b| b.is_ascii_alphanumeric() || b"-._~%+/=:".contains(&b)).then_some(found)
    };
    Some(match (value("state"), value("code")) {
        (Some(state), Some(code)) => Ok(Zeroizing::new(format!("state={state}&code={code}"))),
        _ => Err(anyhow!(tr!("a página de entrada da empresa recusou o acesso", "the company's sign-in page refused access"))),
    })
}

/// How a server is written down in the Vault. Numbers may come as text.
fn server(path: &str, name: &str, folder: &str, data: &Value, role: &str) -> Option<Bookmark> {
    let text = |key: &str| match &data[key] {
        Value::String(s) => s.trim().chars().filter(|c| !c.is_control()).collect(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    };
    let host = text("host");
    let port = match text("port").as_str() {
        "" => 22,
        p => p.parse().ok().filter(|p| *p > 0)?,
    };
    if host.is_empty() || host.contains(char::is_whitespace) {
        return None;
    }
    let or = |value: String, other: &str| if value.is_empty() { other.to_owned() } else { value };
    let tidy = |f: String| f.split('/').map(str::trim).filter(|s| !s.is_empty()).collect::<Vec<_>>().join("/");
    Some(Bookmark {
        id: number(path),
        name: or(text("name"), name),
        folder: tidy(or(text("folder"), folder)),
        host,
        port,
        user: text("user"),
        remote_dir: text("remote_dir"),
        notes: text("notes"),
        company: Some(or(text("role"), role)),
        ..Default::default()
    })
}

/// Always the same number for the same place in the Vault (FNV-1a).
fn number(path: &str) -> u64 {
    let hash = path.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3));
    hash | COMPANY_ID
}

pub struct Servers {
    pub list: Vec<Bookmark>,
    /// Entries without a usable address.
    pub broken: usize,
}

impl Session {
    fn new(http: Http, config: &Config, token: Zeroizing<String>, ours: bool, who: String, auth: &Value) -> Self {
        Self(Arc::new(Inner {
            http,
            config: config.clone(),
            token,
            ours,
            who,
            lease: Mutex::new(Lease::new(auth)),
            expired: AtomicBool::new(false),
        }))
    }

    fn begin(http: Http, config: &Config, auth: &Value) -> Result<Self> {
        let token = Zeroizing::new(auth["client_token"].as_str().unwrap_or_default().to_owned());
        if token.is_empty() {
            if auth["mfa_requirement"].is_object() {
                bail!(tr!(
                    "o Vault pede um segundo fator nessa conta, e isso só funciona aqui entrando pelo navegador",
                    "the Vault asks for a second factor on this account, which only works here when signing in with the browser"
                ));
            }
            bail!(tr!("o Vault não completou a entrada", "the Vault did not complete the sign-in"));
        }
        let who = auth["metadata"]["username"].as_str().or(auth["display_name"].as_str()).unwrap_or(&config.user);
        let who = who.to_owned();
        Ok(Self::new(http, config, token, true, who, auth))
    }

    pub fn who(&self) -> &str {
        &self.0.who
    }

    pub fn expired(&self) -> bool {
        self.0.expired.load(Ordering::Relaxed)
    }

    fn call(&self, path: &str, body: Option<Value>) -> Result<Answer> {
        self.0.http.call(path, Some(&self.0.token), body)
    }

    /// Keeps the sign-in alive while it is used; stops when it has run out.
    fn freshen(&self) -> Result<()> {
        let now = Instant::now();
        let renew = {
            let mut lease = self.0.lease.lock().unwrap();
            if self.expired() || lease.until.is_some_and(|t| t <= now) {
                self.0.expired.store(true, Ordering::Relaxed);
                return Err(Expired.into());
            }
            lease.renew_at.take_if(|t| *t <= now).is_some()
        };
        if renew {
            // Not being allowed to renew is fine: what is left still counts.
            if let Ok(body) = self.call("auth/token/renew-self", Some(json!({}))).and_then(Answer::ok) {
                *self.0.lease.lock().unwrap() = Lease::new(&body["auth"]);
            }
        }
        Ok(())
    }

    /// The Vault says "denied" both for a forbidden thing and for a token that no longer counts.
    fn denied(&self) -> Result<()> {
        if self.call("auth/token/lookup-self", None)?.status == 403 {
            self.0.expired.store(true, Ordering::Relaxed);
            return Err(Expired.into());
        }
        Ok(())
    }

    /// Has the Vault sign a public key for one user of a server. Returns the certificate.
    pub fn sign(&self, role: &str, user: &str, public_key: &str) -> Result<String> {
        self.freshen()?;
        let path = format!("{}/sign/{}", encode(&self.0.config.ssh_mount), encode_part(role));
        let ask = json!({ "public_key": public_key, "valid_principals": user, "cert_type": "user" });
        let answer = self.call(&path, Some(ask))?;
        if answer.status == 403 {
            self.denied()?;
            bail!(
                "{}",
                trf!(
                    "a sua conta no Vault não tem permissão para assinar acessos com a função “{role}”",
                    "your Vault account is not allowed to sign access with the role “{role}”"
                )
            );
        }
        let body = answer.ok().with_context(|| trf!("o Vault não assinou o acesso do usuário “{user}”", "the Vault did not sign access for the user “{user}”"))?;
        let signed = body["data"]["signed_key"].as_str().unwrap_or_default().trim();
        if signed.is_empty() {
            bail!(tr!("o Vault não devolveu o acesso assinado", "the Vault did not return the signed access"));
        }
        Ok(signed.to_owned())
    }

    /// Splits "secret/mao-sshclient" where the secrets engine ends, and tells if it keeps versions.
    fn engine(&self, path: &str) -> Result<(String, String, bool)> {
        let answer = self.call(&format!("sys/internal/ui/mounts/{}", encode(path)), None)?;
        if answer.status == 200 {
            let data = &answer.body["data"];
            if let Some(mount) = data["path"].as_str().map(|p| p.trim_matches('/')) {
                if let Some(rest) = path.strip_prefix(mount) {
                    let versions = data["options"]["version"].as_str() == Some("2");
                    return Ok((mount.to_owned(), rest.trim_matches('/').to_owned(), versions));
                }
            }
        }
        if answer.status == 403 {
            self.denied()?;
        }
        let (mount, rest) = path.split_once('/').unwrap_or((path, ""));
        Ok((mount.to_owned(), rest.to_owned(), true))
    }

    /// Every server this account may read. The ones it may not are left out quietly.
    pub fn servers(&self) -> Result<Servers> {
        self.freshen()?;
        let place = &self.0.config.servers;
        let (mount, root, versions) = self.engine(place)?;
        let at = |kind: &str, rest: &str| {
            let kind = if versions { kind } else { "" };
            let parts: Vec<&str> = [mount.as_str(), kind, rest].into_iter().filter(|p| !p.is_empty()).collect();
            encode(&parts.join("/"))
        };
        let inside = |folder: &str, name: &str| if folder.is_empty() { name.to_owned() } else { format!("{folder}/{name}") };

        // Folders first: (folder inside the root, name).
        let mut found: Vec<(String, String)> = Vec::new();
        let mut folders = vec![(String::new(), 0)];
        while let Some((folder, depth)) = folders.pop() {
            let path = if folder.is_empty() { root.clone() } else { inside(&root, &folder) };
            let answer = self.call(&format!("{}?list=true", at("metadata", &path)), None)?;
            match answer.status {
                404 => continue,
                403 if folder.is_empty() => {
                    self.denied()?;
                    bail!(
                        "{}",
                        trf!(
                            "a sua conta no Vault não pode ver a lista de servidores em “{place}”",
                            "your Vault account cannot see the list of servers at “{place}”"
                        )
                    );
                }
                403 => continue,
                _ => {}
            }
            let body = answer.ok()?;
            for key in body["data"]["keys"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                match key.strip_suffix('/') {
                    Some(sub) if depth < MAX_DEPTH => folders.push((inside(&folder, sub), depth + 1)),
                    Some(_) => {}
                    None => found.push((folder.clone(), key.to_owned())),
                }
            }
            if found.len() > MAX_SERVERS {
                bail!(
                    "{}",
                    trf!(
                        "há servidores demais em “{place}” (o limite é {MAX_SERVERS})",
                        "there are too many servers at “{place}” (the limit is {MAX_SERVERS})"
                    )
                );
            }
        }

        // A few at a time, so a long list over a VPN doesn't take minutes.
        let (next, broken) = (AtomicUsize::new(0), AtomicUsize::new(0));
        let list = Mutex::new(Vec::new());
        let failure = Mutex::new(None);
        std::thread::scope(|s| {
            for _ in 0..found.len().min(8) {
                s.spawn(|| {
                    while let Some((folder, name)) = found.get(next.fetch_add(1, Ordering::Relaxed)) {
                        let path = inside(&root, &inside(folder, name));
                        let answer = match self.call(&at("data", &path), None) {
                            Ok(a) if a.status == 403 || a.status == 404 => continue,
                            Ok(a) => a.ok(),
                            Err(e) => Err(e),
                        };
                        match answer {
                            Ok(body) => {
                                let data = if versions { &body["data"]["data"] } else { &body["data"] };
                                match server(&format!("{mount}/{path}"), name, folder, data, &self.0.config.ssh_role) {
                                    Some(b) => list.lock().unwrap().push(b),
                                    None => drop(broken.fetch_add(1, Ordering::Relaxed)),
                                }
                            }
                            Err(e) => {
                                failure.lock().unwrap().get_or_insert(e);
                                next.store(found.len(), Ordering::Relaxed);
                            }
                        }
                    }
                });
            }
        });
        if let Some(e) = failure.into_inner().unwrap() {
            return Err(e);
        }
        Ok(Servers { list: list.into_inner().unwrap(), broken: broken.into_inner() })
    }

    /// Ends the sign-in at the Vault too, when this program started it.
    pub fn sign_out(&self) {
        if self.0.ours && !self.0.expired.swap(true, Ordering::Relaxed) {
            self.call("auth/token/revoke-self", Some(json!({}))).ok();
        }
    }
}

/// Runs blocking work on a thread of its own, which the program never waits for when closing.
pub async fn off_thread<T: Send + 'static>(work: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    let (done, wait) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || done.send(work()).ok());
    wait.await.unwrap_or_else(|_| Err(anyhow!(tr!("a consulta ao Vault falhou", "the request to the Vault failed"))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_tidied() {
        let is = |a: &str, b: &str| assert_eq!(tidy_address(a).as_deref(), Ok(b), "{a}");
        is(" vault.empresa:8200 ", "https://vault.empresa:8200");
        is("https://vault.empresa:8200/ui/vault/auth?with=ldap", "https://vault.empresa:8200");
        is("http://10.0.0.1:8200/", "http://10.0.0.1:8200");
        is("https://portal.empresa/vault/", "https://portal.empresa/vault");
        for bad in ["", "ftp://x", "https://", "https://a b", "https://eu:senha@vault"] {
            assert!(tidy_address(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn servers_are_read_from_secrets() {
        let get = |data: Value| server("secret/x/web", "web", "Produção", &data, "padrao");
        let b = get(json!({ "host": "10.0.0.5", "port": "2222", "user": "deploy" })).unwrap();
        assert_eq!((b.title(), b.address(), b.folder.as_str()), ("web".into(), "deploy@10.0.0.5:2222".into(), "Produção"));
        assert_eq!(b.company.as_deref(), Some("padrao"));
        assert!(b.id & COMPANY_ID != 0);
        let b = get(json!({ "host": "h", "port": 23, "name": "Site", "folder": " a / b/", "role": "raiz" })).unwrap();
        assert_eq!((b.name.as_str(), b.port, b.folder.as_str(), b.company.as_deref()), ("Site", 23, "a/b", Some("raiz")));
        for bad in [json!({}), json!({ "host": "a b" }), json!({ "host": "h", "port": 0 }), Value::Null] {
            assert!(get(bad).is_none());
        }
    }

    #[test]
    fn only_the_expected_answer_from_the_browser_counts() {
        let ok = |r: &str| callback(r).map(|r| r.map(|q| q.to_string()).ok());
        assert_eq!(ok("GET /oidc/callback?code=a%2Fb&state=xy HTTP/1.1\r\n"), Some(Some("state=xy&code=a%2Fb".into())));
        assert_eq!(ok("GET /oidc/callback?error=denied&state=xy HTTP/1.1\r\n"), Some(None));
        assert_eq!(ok("GET /favicon.ico HTTP/1.1\r\n"), None);
        assert_eq!(ok(""), None);
    }

    #[test]
    fn old_default_names_go_only_where_vault_was_never_set_up() {
        let old = Config { servers: "secret/rusty-ssh".into(), ssh_role: "rusty-ssh".into(), ..Config::default() };
        let mut never = old.clone();
        never.forget_old_defaults();
        assert_eq!((never.servers.as_str(), never.ssh_role.as_str()), ("secret/mao-sshclient", "mao-sshclient"));
        let mut set_up = Config { address: "https://vault.exemplo:8200".into(), ..old.clone() };
        set_up.forget_old_defaults();
        assert_eq!((set_up.servers.as_str(), set_up.ssh_role.as_str()), ("secret/rusty-ssh", "rusty-ssh"));
        let mut own = Config { servers: "kv/servidores".into(), ..Config::default() };
        own.forget_old_defaults();
        assert_eq!(own.servers, "kv/servidores", "names someone typed are never touched");
    }

    #[test]
    fn methods_follow_the_language() {
        use crate::i18n::{with_lang, Lang};
        with_lang(Lang::En, || {
            assert_eq!(Method::Ldap.label(), "Network account (LDAP)");
            assert_eq!(Method::all()[2], (Method::Oidc, "Browser (single sign-on)"));
            assert_eq!(Config::default().check().unwrap_err(), "Fill in the Vault address.");
        });
        with_lang(Lang::Pt, || assert_eq!(Method::all()[0], (Method::Userpass, "Usuário e senha do Vault")));
    }

    #[test]
    fn paths_are_escaped() {
        assert_eq!(encode("a b/ç"), "a%20b/%C3%A7");
        assert_eq!(encode_part("rede/ana"), "rede%2Fana");
    }
}
