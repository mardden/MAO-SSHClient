//! The company's Vault, from signing in to a terminal opened with a key signed for the occasion.

#[allow(dead_code)]
#[path = "support/hashi.rs"]
mod hashi;
#[allow(dead_code)]
#[path = "support/server.rs"]
mod server;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use mao_sshclient::company::{self, off_thread, Config, Method, Session};
use mao_sshclient::ssh::{self, Command, Event, HostAnswer, Target};
use mao_sshclient::term::Terminal;
use mao_sshclient::vault::{Bookmark, KnownHost};
use serde_json::json;
use tokio::sync::mpsc;

fn config(address: &str) -> Config {
    Config { address: address.into(), user: "ana".into(), ..Default::default() }
}

async fn enter(config: &Config, secret: &str) -> anyhow::Result<Session> {
    let (config, secret) = (config.clone(), secret.to_owned());
    off_thread(move || company::sign_in(&config, &secret)).await
}

async fn servers(session: &Session) -> anyhow::Result<company::Servers> {
    let session = session.clone();
    off_thread(move || session.servers()).await
}

/// Opens a terminal; returns what it says, or why it closed.
async fn connect(session: &Session, bookmark: Bookmark, known: Vec<KnownHost>, line: &str, wanted: &str) -> Result<String, String> {
    let target = Target { bookmark, jump: None, known, keepalive: false, company: Some(session.clone()), record: None };
    let terminal = Arc::new(Mutex::new(Terminal::new(120, 24, 1000)));
    let (send, commands) = mpsc::unbounded_channel();
    let (sink, mut events) = mpsc::unbounded_channel();
    let emit: ssh::Emit = Arc::new(move |e| drop(sink.send(e)));
    tokio::spawn(ssh::run(target, terminal.clone(), commands, emit));
    let work = async {
        while let Some(e) = events.recv().await {
            match e {
                Event::Connected => drop(send.send(Command::Input(format!("{line}\r").into_bytes()))),
                Event::Host(q) => drop(q.answer.send(HostAnswer::Once)),
                Event::Secret(q) => return Err(format!("asked: {}", q.text)),
                Event::Closed(why) => return Err(why.unwrap_or_default()),
                Event::Output => {
                    let text = terminal.lock().unwrap().all_text();
                    if text.contains(wanted) {
                        return Ok(text);
                    }
                }
                _ => {}
            }
        }
        Err("ended".into())
    };
    tokio::time::timeout(Duration::from_secs(20), work).await.expect("it answers in time")
}

async fn world() -> (hashi::TestVault, server::TestServer, Vec<KnownHost>) {
    let vault = hashi::start().await;
    let login = server::Login { authority: Some(vault.ca.clone()), ..Default::default() };
    let server = server::start(std::env::temp_dir(), login, "web").await;
    let known = vec![KnownHost { host: "127.0.0.1".into(), port: server.port, key: server.key.clone() }];
    vault.state.lock().unwrap().servers = vec![
        ("mao-sshclient/web".into(), Some(json!({ "host": "127.0.0.1", "port": server.port, "user": "ana" }))),
        ("mao-sshclient/Produção/banco 1".into(), Some(json!({ "host": "10.0.0.9", "user": "raiz", "name": "Banco" }))),
        ("mao-sshclient/Produção/secreto".into(), None),
        ("mao-sshclient/quebrado".into(), Some(json!({ "ip": "10.0.0.1" }))),
    ];
    (vault, server, known)
}

#[tokio::test(flavor = "multi_thread")]
async fn from_the_account_to_the_terminal() {
    let (vault, server, known) = world().await;
    let session = enter(&config(&vault.address), hashi::PASSWORD).await.unwrap();
    assert_eq!(session.who(), "ana");
    let mut found = servers(&session).await.unwrap();
    found.list.sort_by_key(|b| b.title());
    let seen: Vec<_> = found.list.iter().map(|b| (b.title(), b.folder.clone(), b.address())).collect();
    let web = format!("ana@127.0.0.1:{}", server.port);
    assert_eq!(seen, [
        ("Banco".into(), "Produção".into(), "raiz@10.0.0.9:22".into()),
        ("web".to_owned(), String::new(), web),
    ]);
    assert_eq!(found.broken, 1);

    let text = connect(&session, found.list[1].clone(), known.clone(), "echo entrei", "\nentrei").await.unwrap();
    assert!(text.contains("Bem-vindo"));
    connect(&session, found.list[1].clone(), known, "echo de novo", "\nde novo").await.unwrap();
    let signed = vault.state.lock().unwrap().signed.clone();
    assert_eq!(signed[0]["valid_principals"], "ana");
    assert_ne!(signed[0]["public_key"], signed[1]["public_key"], "each connection has its own key");

    let leaving = session.clone();
    off_thread(move || Ok(leaving.sign_out())).await.unwrap();
    assert!(vault.state.lock().unwrap().tokens.is_empty(), "the Vault ended it too");
}

#[tokio::test(flavor = "multi_thread")]
async fn refusals_are_explained_and_never_fall_back_to_a_password() {
    let (vault, _server, known) = world().await;
    let config = config(&vault.address);
    let why = enter(&config, "errada").await.err().unwrap().to_string();
    assert!(why.contains("usuário ou a senha"), "{why}");

    let session = enter(&config, hashi::PASSWORD).await.unwrap();
    let web = servers(&session).await.unwrap().list.into_iter().find(|b| b.title() == "web").unwrap();
    let go = |b: Bookmark| connect(&session, b, known.clone(), "", "never");

    let why = go(Bookmark { user: "root".into(), ..web.clone() }).await.unwrap_err();
    assert!(why.contains("root is not a valid value"), "{why}");
    let why = go(Bookmark { company: Some("outra".into()), ..web.clone() }).await.unwrap_err();
    assert!(why.contains("não tem permissão") && why.contains("outra"), "{why}");
    vault.state.lock().unwrap().extensions.clear();
    let why = go(web.clone()).await.unwrap_err();
    assert!(why.contains("permit-pty"), "{why}");
    vault.state.lock().unwrap().extensions.push("permit-pty".into());

    // A server that trusts somebody else.
    let login = server::Login { authority: Some(server::new_key().public_key().clone()), password: Some("x".into()), ..Default::default() };
    let other = server::start(std::env::temp_dir(), login, "outro").await;
    let why = go(Bookmark { port: other.port, ..web.clone() }).await.unwrap_err();
    assert!(why.contains("não aceitou o acesso assinado"), "{why}");

    // The administrator withdraws the account.
    assert!(!session.expired());
    vault.state.lock().unwrap().tokens.clear();
    let why = go(web).await.unwrap_err();
    assert!(why.contains("venceu") && session.expired(), "{why}");
}

#[tokio::test(flavor = "multi_thread")]
async fn other_ways_in_and_the_older_kind_of_secrets() {
    let (vault, _server, _) = world().await;
    vault.state.lock().unwrap().versions = false;
    let base = config(&vault.address);
    let ldap = enter(&Config { method: Method::Ldap, ..base.clone() }, hashi::PASSWORD).await.unwrap();
    assert_eq!(servers(&ldap).await.unwrap().list.len(), 2);

    // A pasted token keeps working after leaving here: it isn't ours to end.
    let token = vault.state.lock().unwrap().tokens[0].clone();
    let config = Config { method: Method::Token, ..base.clone() };
    let pasted = enter(&config, &format!(" {token}\n")).await.unwrap();
    assert_eq!(servers(&pasted).await.unwrap().list.len(), 2);
    let leaving = pasted.clone();
    off_thread(move || Ok(leaving.sign_out())).await.unwrap();
    assert_eq!(vault.state.lock().unwrap().tokens.len(), 1);
    assert!(enter(&config, "hvs.outro").await.is_err());

    // The browser, played by a small request to the page it was given.
    let config = Config { method: Method::Oidc, ..base };
    let session = company::sign_in_with_browser(config, |address| {
        let query = address.split_once("/oidc/callback?").unwrap().1.to_owned();
        tokio::spawn(async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            for (page, wanted) in [("/favicon.ico?x".to_owned(), "404"), (format!("/oidc/callback?{query}"), "200")] {
                let mut s = tokio::net::TcpStream::connect(("127.0.0.1", 8250)).await.unwrap();
                s.write_all(format!("GET {page} HTTP/1.1\r\nHost: localhost\r\n\r\n").as_bytes()).await.unwrap();
                let mut reply = String::new();
                s.read_to_string(&mut reply).await.unwrap();
                assert!(reply.starts_with(&format!("HTTP/1.1 {wanted}")), "{reply}");
            }
        });
        Ok(())
    });
    assert_eq!(session.await.unwrap().who(), "ana");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_short_sign_in_is_renewed_while_used_and_runs_out_otherwise() {
    let (vault, _server, _) = world().await;
    vault.state.lock().unwrap().lease = 2;
    let session = enter(&config(&vault.address), hashi::PASSWORD).await.unwrap();
    tokio::time::sleep(Duration::from_millis(1200)).await;
    servers(&session).await.unwrap();
    assert_eq!(vault.state.lock().unwrap().renewed, 1);
    tokio::time::sleep(Duration::from_millis(1200)).await;
    servers(&session).await.unwrap();
    tokio::time::sleep(Duration::from_millis(2200)).await;
    assert!(servers(&session).await.is_err() && session.expired());
}

/// Against a real HashiCorp Vault and a real OpenSSH server: see tools/real-vault.sh.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs the servers that tools/real-vault.sh starts"]
async fn with_the_real_programs() {
    let var = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("{name} is set by the script"));
    let me = var("TEST_USER");
    let mut config = config(&var("TEST_VAULT"));
    let why = enter(&config, "senha-da-ana").await.err().unwrap().to_string();
    assert!(why.contains("não confia no certificado"), "{why}");
    config.ca = std::fs::read_to_string(var("TEST_CA")).unwrap();
    let why = enter(&config, "errada").await.err().unwrap().to_string();
    assert!(why.contains("usuário ou a senha"), "{why}");
    let nowhere = Config { mount: "outro".into(), ..config.clone() };
    let why = enter(&nowhere, "senha-da-ana").await.err().unwrap().to_string();
    assert!(why.contains("caminho do login (“outro”)"), "{why}");

    let session = enter(&config, "senha-da-ana").await.unwrap();
    let mut found = servers(&session).await.unwrap();
    found.list.sort_by_key(|b| b.title());
    let names: Vec<_> = found.list.iter().map(|b| (b.title(), b.folder.clone())).collect();
    assert_eq!(names, [("banco".to_owned(), "Produção".to_owned()), ("web".into(), "".into())], "not the forbidden one");
    let web = found.list[1].clone();
    let text = connect(&session, web.clone(), Vec::new(), "echo $((40+2)) $USER_IS_HERE", "\n42").await.unwrap();
    println!("{text}");

    let why = connect(&session, Bookmark { user: "root".into(), ..web.clone() }, Vec::new(), "", "never").await.unwrap_err();
    println!("other user: {why}");
    assert!(why.contains("não assinou"), "{why}");
    let why = connect(&session, Bookmark { company: Some("curta".into()), ..web.clone() }, Vec::new(), "", "never").await.unwrap_err();
    println!("other role: {why}");
    assert!(why.contains("não tem permissão"), "{why}");

    // The older kind of secrets, in a list of its own.
    let old = enter(&Config { servers: "antigo/servidores".into(), ..config.clone() }, "senha-da-ana").await.unwrap();
    assert_eq!(servers(&old).await.unwrap().list.len(), 1);

    let leaving = session.clone();
    off_thread(move || Ok(leaving.sign_out())).await.unwrap();
    assert!(connect(&session, web, Vec::new(), "", "never").await.unwrap_err().contains("venceu"));
    let _ = me;
}
