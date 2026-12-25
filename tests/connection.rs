//! Real connections against the small server in `support/`.

#[path = "support/server.rs"]
mod server;

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use mao_sshclient::sftp::{Entry, Overwrite, SftpCommand, SftpEvent, Transfer, TransferState};
use mao_sshclient::ssh::{self, Command, Event, HostAnswer, Target};
use mao_sshclient::term::Terminal;
use mao_sshclient::vault::{AuthKind, Bookmark, KnownHost};
use server::{start, Login, TestServer};
use tokio::sync::mpsc;

/// A temporary folder that disappears with the test.
struct Temp(PathBuf);

impl Temp {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("mao-sshclient-test-{:x}", rand::random::<u64>()));
        std::fs::create_dir_all(dir.join("remoto/home/ana/projetos/site")).unwrap();
        std::fs::create_dir_all(dir.join("local")).unwrap();
        std::fs::write(dir.join("remoto/home/ana/leia-me.txt"), "olá\n").unwrap();
        std::fs::write(dir.join("remoto/home/ana/projetos/site/índice.html"), "<h1>oi</h1>").unwrap();
        Self(dir)
    }
    fn remote(&self) -> PathBuf {
        self.0.join("remoto")
    }
    fn home(&self, name: &str) -> PathBuf {
        self.0.join("remoto/home/ana").join(name)
    }
    fn local(&self, name: &str) -> PathBuf {
        self.0.join("local").join(name)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).ok();
    }
}

struct Client {
    terminal: Arc<Mutex<Terminal>>,
    send: mpsc::UnboundedSender<Command>,
    events: mpsc::UnboundedReceiver<Event>,
}

fn target(server: &TestServer, bookmark: Bookmark) -> Target {
    let known = vec![KnownHost { host: "127.0.0.1".into(), port: server.port, key: server.key.clone() }];
    let bookmark = Bookmark { host: "127.0.0.1".into(), port: server.port, user: "ana".into(), ..bookmark };
    Target { bookmark, jump: None, known, keepalive: true, company: None, record: None }
}

fn with_password(password: &str) -> Bookmark {
    Bookmark { password: password.into(), ..Default::default() }
}

fn password_login() -> Login {
    Login { password: Some("certa".into()), ..Default::default() }
}

fn connect(target: Target) -> Client {
    let terminal = Arc::new(Mutex::new(Terminal::new(80, 24, 1000)));
    let (send, commands) = mpsc::unbounded_channel();
    let (sink, events) = mpsc::unbounded_channel();
    let emit: ssh::Emit = Arc::new(move |e| drop(sink.send(e)));
    tokio::spawn(ssh::run(target, terminal.clone(), commands, emit));
    Client { terminal, send, events }
}

impl Client {
    /// The first event `pick` recognises.
    async fn until<T>(&mut self, mut pick: impl FnMut(Event) -> Option<T>) -> T {
        let wait = async {
            loop {
                match self.events.recv().await.expect("the connection task is alive") {
                    Event::Closed(why) => match pick(Event::Closed(why.clone())) {
                        Some(x) => return x,
                        None => panic!("closed early: {why:?}"),
                    },
                    e => {
                        if let Some(x) = pick(e) {
                            return x;
                        }
                    }
                }
            }
        };
        tokio::time::timeout(Duration::from_secs(20), wait).await.expect("in time")
    }

    async fn connected(&mut self) {
        self.until(|e| matches!(e, Event::Connected).then_some(())).await
    }

    async fn closed(&mut self) -> Option<String> {
        self.until(|e| if let Event::Closed(why) = e { Some(why) } else { None }).await
    }

    async fn listing(&mut self) -> (String, Vec<Entry>) {
        self.until(|e| match e {
            Event::Sftp(SftpEvent::Listing { path, entries }) => Some((path.to_string(), entries)),
            Event::Sftp(SftpEvent::Failed(e)) => panic!("{e}"),
            _ => None,
        })
        .await
    }

    async fn sees(&mut self, text: &str) {
        for _ in 0..400 {
            if self.terminal.lock().unwrap().all_text().contains(text) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("{text:?} never appeared in:\n{}", self.terminal.lock().unwrap().all_text());
    }

    fn sftp(&self, c: SftpCommand) {
        self.send.send(Command::Sftp(c)).ok().unwrap();
    }

    /// Runs a transfer to its end, answering every "replace?" with `answer`.
    async fn transfer(&mut self, c: SftpCommand, answer: Overwrite) -> Arc<Transfer> {
        self.sftp(c);
        let mut current: Option<Arc<Transfer>> = None;
        self.until(|e| match e {
            Event::Sftp(SftpEvent::Started(t)) => {
                current = Some(t);
                None
            }
            Event::Sftp(SftpEvent::Conflict(c)) => {
                c.answer.send(answer).unwrap();
                None
            }
            Event::Sftp(SftpEvent::Progress) => current.clone().filter(|t| !t.active()),
            Event::Sftp(SftpEvent::Failed(e)) => panic!("{e}"),
            _ => None,
        })
        .await
    }
}

/// Connects to a server offering only `kex` (plus the protocol's markers) and returns what was agreed.
async fn agreed_kex(kex: Option<&[russh::kex::Name]>) -> String {
    use russh::kex::{EXTENSION_OPENSSH_STRICT_KEX_AS_SERVER, EXTENSION_SUPPORT_AS_SERVER};
    let temp = Temp::new();
    let kex = kex.map(|k| [k, &[EXTENSION_SUPPORT_AS_SERVER, EXTENSION_OPENSSH_STRICT_KEX_AS_SERVER]].concat());
    let server = start(temp.remote(), Login { kex, ..password_login() }, "web").await;
    let mut c = connect(target(&server, with_password("certa")));
    let agreed = c.until(|e| if let Event::Kex(k) = e { Some(k) } else { None }).await;
    c.connected().await;
    agreed
}

#[tokio::test(flavor = "multi_thread")]
async fn post_quantum_key_exchange_comes_first_and_classic_still_works() {
    use russh::kex::*;
    // A server like OpenSSH 10, offering everything: ML-KEM wins.
    let everything = [MLKEM768X25519_SHA256, SNTRUP761X25519_SHA512, CURVE25519, ECDH_SHA2_NISTP256];
    assert_eq!(agreed_kex(Some(&everything)).await, "mlkem768x25519-sha256");
    // Even when the server lists the classic one first, the client's order decides.
    assert_eq!(agreed_kex(Some(&[CURVE25519, MLKEM768X25519_SHA256])).await, "mlkem768x25519-sha256");
    // Like OpenSSH 9.0 to 9.8: sntrup761, still post-quantum.
    let agreed = agreed_kex(Some(&[CURVE25519, SNTRUP761X25519_SHA512_OPENSSH])).await;
    assert_eq!(agreed, "sntrup761x25519-sha512@openssh.com");
    assert!(ssh::post_quantum(&agreed));
    // An older server without either: a classic method, and the connection goes on.
    let agreed = agreed_kex(Some(&[CURVE25519])).await;
    assert_eq!(agreed, "curve25519-sha256");
    assert!(!ssh::post_quantum(&agreed));
    assert_eq!(agreed_kex(Some(&[DH_G14_SHA256])).await, "diffie-hellman-group14-sha256");
}

/// Against a real OpenSSH on this computer: MAO_REAL_SSH=port:password, user "ana", and the key
/// exchange it should agree in MAO_REAL_KEX. Any host key is taken.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a local OpenSSH server, see the comment"]
async fn post_quantum_with_a_real_openssh() {
    let wanted = std::env::var("MAO_REAL_KEX").unwrap();
    let real = std::env::var("MAO_REAL_SSH").unwrap();
    let (port, password) = real.split_once(':').unwrap();
    let bookmark = Bookmark { host: "127.0.0.1".into(), port: port.parse().unwrap(), user: "ana".into(), ..with_password(password) };
    let target = Target { bookmark, jump: None, known: vec![], keepalive: false, company: None, record: None };
    let mut c = connect(target);
    let agreed = c
        .until(|e| match e {
            Event::Host(q) => {
                q.answer.send(HostAnswer::Once).ok();
                None
            }
            Event::Kex(k) => Some(k),
            _ => None,
        })
        .await;
    c.connected().await;
    assert_eq!(agreed, wanted);
}

#[tokio::test(flavor = "multi_thread")]
async fn shell_typing_resizing_and_leaving() {
    let temp = Temp::new();
    let server = start(temp.remote(), password_login(), "web").await;
    let mut c = connect(target(&server, Bookmark { command: "echo inicio".into(), ..with_password("certa") }));
    c.connected().await;
    c.sees("inicio").await;
    c.send.send(Command::Resize(101, 33)).ok();
    c.send.send(Command::Input(b"tamanho\r".to_vec())).ok();
    c.sees("101x33").await;
    c.send.send(Command::Input("echo coração\r".into())).ok();
    c.sees("\ncoração").await;
    c.send.send(Command::Input(b"exit\r".to_vec())).ok();
    assert_eq!(c.closed().await, None);
    assert_eq!(server.seen.lock().unwrap().sizes[0], (80, 24));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unknown_server_is_only_used_after_a_yes() {
    let temp = Temp::new();
    let server = start(temp.remote(), password_login(), "web").await;
    for (answer, enters) in [(HostAnswer::Refuse, false), (HostAnswer::Always, true)] {
        let mut t = target(&server, with_password("certa"));
        t.known.clear();
        let mut c = connect(t);
        let q = c.until(|e| if let Event::Host(q) = e { Some(q) } else { None }).await;
        assert!(q.fingerprint.starts_with("SHA256:") && q.previous.is_none());
        assert_eq!(q.key, server.key.trim());
        q.answer.send(answer).unwrap();
        if enters {
            c.connected().await;
        } else {
            assert!(c.closed().await.unwrap().contains("identidade"));
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_changed_server_key_is_reported_as_changed() {
    let temp = Temp::new();
    let server = start(temp.remote(), password_login(), "web").await;
    let other = server::new_key().public_key().to_openssh().unwrap();
    let mut t = target(&server, with_password("certa"));
    t.known[0].key = other;
    let mut c = connect(t);
    let q = c.until(|e| if let Event::Host(q) = e { Some(q) } else { None }).await;
    assert!(q.previous.is_some_and(|p| p.starts_with("SHA256:") && p != q.fingerprint));
    drop(q.answer); // closing the question is a "no"
    assert!(c.closed().await.is_some());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_wrong_saved_password_leads_to_a_question() {
    let temp = Temp::new();
    let server = start(temp.remote(), password_login(), "web").await;
    let mut c = connect(target(&server, with_password("antiga")));
    for (try_, text) in [("errada", "Senha incorreta"), ("certa", "Senha incorreta")] {
        let q = c.until(|e| if let Event::Secret(q) = e { Some(q) } else { None }).await;
        assert!(q.text.contains(text), "{}", q.text);
        assert!(!q.fields[0].1, "a password is never shown while typing");
        q.answer.send(Some(vec![try_.into()])).unwrap();
    }
    let typed = c.until(|e| if let Event::TypedPassword(p) = e { Some(p) } else { None }).await;
    assert_eq!(typed, "certa");
    c.connected().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn it_gives_up_after_three_typed_passwords() {
    let temp = Temp::new();
    let server = start(temp.remote(), password_login(), "web").await;
    let mut c = connect(target(&server, Bookmark { auth: AuthKind::Ask, ..Default::default() }));
    let mut asked = 0;
    let why = c
        .until(|e| match e {
            Event::Secret(q) => {
                asked += 1;
                q.answer.send(Some(vec!["errada".into()])).unwrap();
                None
            }
            Event::Closed(why) => Some(why),
            _ => None,
        })
        .await;
    assert_eq!(asked, 3);
    assert!(why.unwrap().contains("recusou"));
}

#[tokio::test(flavor = "multi_thread")]
async fn private_key_plain_and_with_a_phrase() {
    let temp = Temp::new();
    let key = server::new_key();
    let login = Login { public_key: Some(key.public_key().clone()), ..Default::default() };
    let server = start(temp.remote(), login, "web").await;
    let plain = key.to_openssh(Default::default()).unwrap().to_string();
    let bookmark = |text: String| Bookmark { auth: AuthKind::Key, key_text: text, ..Default::default() };
    connect(target(&server, bookmark(plain))).connected().await;

    let seed: [u8; 16] = rand::random();
    let kdf = russh::keys::ssh_key::Kdf::Bcrypt { salt: seed.to_vec(), rounds: 4 };
    let cipher = russh::keys::ssh_key::Cipher::Aes256Ctr;
    let locked = key.encrypt_with(cipher, kdf, rand::random(), "frase").unwrap();
    let locked = locked.to_openssh(Default::default()).unwrap().to_string();
    let mut c = connect(target(&server, bookmark(locked)));
    for phrase in ["errada", "frase"] {
        let q = c.until(|e| if let Event::Secret(q) = e { Some(q) } else { None }).await;
        q.answer.send(Some(vec![phrase.into()])).unwrap();
    }
    c.connected().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn keyboard_interactive_uses_the_saved_password_but_asks_for_codes() {
    let temp = Temp::new();
    let login = |q: &str| Login { question: Some((q.into(), "123".into())), ..Default::default() };
    let server = start(temp.remote(), login("Password: "), "web").await;
    connect(target(&server, with_password("123"))).connected().await;

    let server = start(temp.remote(), login("Verification code: "), "web").await;
    let mut c = connect(target(&server, with_password("minha senha")));
    let q = c.until(|e| if let Event::Secret(q) = e { Some(q) } else { None }).await;
    assert_eq!(q.fields[0].0, "Verification code");
    q.answer.send(Some(vec!["123".into()])).unwrap();
    c.connected().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn through_a_jump_host() {
    let temp = Temp::new();
    let gate = start(temp.remote(), password_login(), "salto").await;
    let inside = start(temp.remote(), password_login(), "interno").await;
    let mut t = target(&inside, with_password("certa"));
    t.jump = Some(Box::new(target(&gate, with_password("certa"))));
    let mut c = connect(t);
    c.connected().await;
    c.sees("ana@interno").await;
    assert_eq!(gate.seen.lock().unwrap().tunnels, 1);
    assert_eq!(c.listing().await.0, "/home/ana");
}

#[tokio::test(flavor = "multi_thread")]
async fn unreachable_server_explains_itself() {
    let temp = Temp::new();
    let server = start(temp.remote(), password_login(), "web").await;
    let mut t = target(&server, with_password("certa"));
    let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    t.bookmark.port = free.local_addr().unwrap().port();
    drop(free);
    assert!(connect(t).closed().await.unwrap().contains("não foi possível chegar"));
}

#[tokio::test(flavor = "multi_thread")]
async fn follows_the_terminal_folder() {
    let temp = Temp::new();
    let server = start(temp.remote(), password_login(), "web").await;
    let mut c = connect(target(&server, with_password("certa")));
    c.connected().await;
    c.send.send(Command::FollowFolder(true)).ok();
    let folder = c.until(|e| if let Event::Folder(f) = e { Some(f) } else { None }).await;
    assert_eq!(folder, "/home/ana/projetos");
}

#[tokio::test(flavor = "multi_thread")]
async fn browsing_and_changing_files() {
    let temp = Temp::new();
    let server = start(temp.remote(), password_login(), "web").await;
    let mut c = connect(target(&server, with_password("certa")));
    let (path, entries) = c.listing().await;
    assert_eq!(path, "/home/ana");
    let names: Vec<_> = entries.iter().map(|e| (e.name.as_str(), e.is_dir)).collect();
    assert_eq!(names, [("projetos", true), ("leia-me.txt", false)]);
    assert_eq!(entries[1].access, "rw-r--r--");

    let changed = |e| match e {
        Event::Sftp(SftpEvent::Changed(p)) => Some(p.to_string()),
        Event::Sftp(SftpEvent::Failed(e)) => panic!("{e}"),
        _ => None,
    };
    c.sftp(SftpCommand::NewFolder("/home/ana/novo".into()));
    assert_eq!(c.until(changed).await, "/home/ana");
    c.sftp(SftpCommand::NewFile("/home/ana/novo/a.txt".into()));
    assert_eq!(c.until(changed).await, "/home/ana/novo");
    c.sftp(SftpCommand::Rename("/home/ana/novo/a.txt".into(), "/home/ana/novo/b.txt".into()));
    c.until(changed).await;
    assert!(temp.home("novo/b.txt").is_file());

    // A name already in use is never overwritten by "new file" or "rename".
    for command in [
        SftpCommand::NewFile("/home/ana/leia-me.txt".into()),
        SftpCommand::Rename("/home/ana/novo/b.txt".into(), "/home/ana/leia-me.txt".into()),
    ] {
        c.sftp(command);
        let why = c.until(|e| if let Event::Sftp(SftpEvent::Failed(e)) = e { Some(e) } else { None }).await;
        assert!(why.contains("já existe"), "{why}");
    }
    assert_eq!(std::fs::read_to_string(temp.home("leia-me.txt")).unwrap(), "olá\n");

    c.sftp(SftpCommand::Enter("/home/ana/projetos".into()));
    assert_eq!(c.listing().await.0, "/home/ana/projetos");
    c.sftp(SftpCommand::Enter("/home/ana/leia-me.txt".into()));
    c.until(|e| matches!(e, Event::Sftp(SftpEvent::IsFile(_))).then_some(())).await;

    c.sftp(SftpCommand::Delete(vec!["/home/ana/novo".into(), "/home/ana/projetos".into()]));
    c.until(changed).await;
    assert!(!temp.home("novo").exists() && !temp.home("projetos").exists());
    assert!(temp.home("leia-me.txt").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn sending_and_receiving() {
    let temp = Temp::new();
    let server = start(temp.remote(), password_login(), "web").await;
    let mut c = connect(target(&server, with_password("certa")));
    c.listing().await;

    // A big file goes up and comes back identical, with its date.
    let big: Vec<u8> = (0..5_000_003u32).map(|i| (i.wrapping_mul(2654435761) >> 24) as u8).collect();
    std::fs::write(temp.local("grande.bin"), &big).unwrap();
    let old = std::time::UNIX_EPOCH + Duration::from_secs(1_500_000_000);
    std::fs::OpenOptions::new().write(true).open(temp.local("grande.bin")).unwrap().set_modified(old).unwrap();
    let up = |files| SftpCommand::Upload { files, to: "/home/ana".into(), keep_dates: true };
    let t = c.transfer(up(vec![temp.local("grande.bin")]), Overwrite::Yes).await;
    assert_eq!(t.state(), TransferState::Done);
    assert_eq!(t.done.load(Ordering::Relaxed), big.len() as u64);
    assert!(std::fs::read(temp.home("grande.bin")).unwrap() == big);
    assert_eq!(std::fs::metadata(temp.home("grande.bin")).unwrap().modified().unwrap(), old);

    let down = |file: &str| SftpCommand::Download {
        files: vec![format!("/home/ana/{file}").into()],
        to: temp.local("volta"),
        keep_dates: true,
    };
    std::fs::create_dir(temp.local("volta")).unwrap();
    // A file of the person's that happens to have the temporary name stays as it was.
    std::fs::write(temp.local("volta/grande.bin.parcial"), "meu rascunho").unwrap();
    let t = c.transfer(down("grande.bin"), Overwrite::Yes).await;
    assert_eq!(t.state(), TransferState::Done);
    assert!(std::fs::read(temp.local("volta/grande.bin")).unwrap() == big);
    assert_eq!(std::fs::read_to_string(temp.local("volta/grande.bin.parcial")).unwrap(), "meu rascunho");
    assert!(!temp.local("volta/grande.bin.2.parcial").exists());
    std::fs::remove_file(temp.local("volta/grande.bin.parcial")).unwrap();
    assert_eq!(std::fs::metadata(temp.local("volta/grande.bin")).unwrap().modified().unwrap(), old);

    // Whole folders, accents included.
    let t = c.transfer(down("projetos"), Overwrite::Yes).await;
    assert_eq!(t.state(), TransferState::Done);
    let page = temp.local("volta/projetos/site/índice.html");
    assert_eq!(std::fs::read_to_string(&page).unwrap(), "<h1>oi</h1>");

    // "Skip" keeps what was there; "yes" replaces it.
    std::fs::write(&page, "meu").unwrap();
    c.transfer(down("projetos"), Overwrite::Skip).await;
    assert_eq!(std::fs::read_to_string(&page).unwrap(), "meu");
    c.transfer(down("projetos"), Overwrite::Yes).await;
    assert_eq!(std::fs::read_to_string(&page).unwrap(), "<h1>oi</h1>");

    std::fs::write(&page, "novo").unwrap();
    c.transfer(up(vec![temp.local("volta/projetos")]), Overwrite::SkipAll).await;
    assert_eq!(std::fs::read_to_string(temp.home("projetos/site/índice.html")).unwrap(), "<h1>oi</h1>");
    c.transfer(up(vec![temp.local("volta/projetos")]), Overwrite::YesToAll).await;
    assert_eq!(std::fs::read_to_string(temp.home("projetos/site/índice.html")).unwrap(), "novo");
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelling_leaves_no_half_files() {
    let temp = Temp::new();
    let server = start(temp.remote(), password_login(), "web").await;
    let mut c = connect(target(&server, with_password("certa")));
    c.listing().await;
    let big = vec![7u8; 60_000_000];
    std::fs::write(temp.local("a.bin"), &big).unwrap();
    std::fs::write(temp.home("b.bin"), &big).unwrap();
    let commands = [
        SftpCommand::Upload { files: vec![temp.local("a.bin")], to: "/home/ana".into(), keep_dates: true },
        SftpCommand::Download { files: vec!["/home/ana/b.bin".into()], to: temp.local(""), keep_dates: true },
    ];
    for command in commands {
        c.sftp(command);
        let mut current: Option<Arc<Transfer>> = None;
        let t = c
            .until(|e| match e {
                Event::Sftp(SftpEvent::Started(t)) => {
                    current = Some(t);
                    None
                }
                Event::Sftp(SftpEvent::Progress) => {
                    let t = current.clone().unwrap();
                    t.cancel.store(true, Ordering::Relaxed);
                    (!t.active()).then_some(t)
                }
                _ => None,
            })
            .await;
        assert_eq!(t.state(), TransferState::Cancelled);
    }
    assert!(!temp.home("a.bin").exists());
    assert_eq!(std::fs::read_dir(temp.local("")).unwrap().count(), 1, "only a.bin is there");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_output_is_kept_in_a_file() {
    let temp = Temp::new();
    let server = start(temp.remote(), password_login(), "web").await;
    let plan = |name: &str| mao_sshclient::record::Plan { folder: temp.local(name), name: "Site".into() };
    let mut t = target(&server, with_password("certa"));
    t.record = Some(plan("um"));
    let mut c = connect(t);
    c.until(|e| matches!(e, Event::Connected).then_some(())).await;
    let shows = |c: &Client, text: &str| c.terminal.lock().unwrap().all_text().contains(text);
    for (line, folder) in [("echo primeiro", Some("dois")), ("echo segundo", None), ("echo terceiro", None)] {
        let answer = format!("\n{}", line.trim_start_matches("echo "));
        c.send.send(Command::Input(format!("{line}\r").into_bytes())).unwrap();
        while !shows(&c, &answer) {
            c.until(|e| matches!(e, Event::Output).then_some(())).await;
        }
        c.send.send(Command::Record(folder.map(plan))).unwrap();
    }
    c.send.send(Command::Close).unwrap();
    c.until(|e| matches!(e, Event::Closed(_)).then_some(())).await;
    let read = |name: &str| {
        let files: Vec<_> = std::fs::read_dir(temp.local(name)).unwrap().map(|f| f.unwrap().path()).collect();
        assert_eq!(files.len(), 1);
        std::fs::read_to_string(&files[0]).unwrap()
    };
    let (one, two) = (read("um"), read("dois"));
    assert!(one.contains("Bem-vindo ao servidor de teste web\n") && one.contains("\nprimeiro\n"), "{one}");
    assert!(!one.contains("segundo") && !one.contains('\x1b'));
    assert!(two.contains("\nsegundo\n") && !two.contains("terceiro"), "{two}");

    // A folder that can't be made is said, and the session goes on.
    std::fs::write(temp.local("arquivo"), "").unwrap();
    let mut t = target(&server, with_password("certa"));
    t.record = Some(plan("arquivo/dentro"));
    let mut c = connect(t);
    let why = c.until(|e| if let Event::RecordFailed(why) = e { Some(why) } else { None }).await;
    assert!(why.contains("Não foi possível gravar"), "{why}");
    c.until(|e| matches!(e, Event::Connected).then_some(())).await;
}
