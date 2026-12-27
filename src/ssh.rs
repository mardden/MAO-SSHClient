//! One SSH connection: verifies the server, signs in, runs the shell and starts the file browser.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{anyhow, bail, Context as _, Result};
use russh::client::{self, AuthResult, Handle, KeyboardInteractiveAuthResponse};
use russh::keys::{decode_secret_key, HashAlg, PrivateKeyWithHashAlg, PublicKeyOrCertificate};
use russh::Names;
use russh::{kex, ChannelMsg, MethodKind, MethodSet, Pty};
use tokio::sync::{mpsc, oneshot};

use crate::company;
use crate::record::{Plan, Recorder};
use crate::sftp::{self, SftpCommand, SftpEvent};
use crate::term::Terminal;
use crate::vault::{AuthKind, Bookmark, KnownHost};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
/// The original sends SSH keepalives every 60 seconds.
const KEEPALIVE: Duration = Duration::from_secs(60);
const PASSWORD_TRIES: usize = 3;

pub enum Command {
    Input(Vec<u8>),
    Resize(usize, usize),
    Sftp(SftpCommand),
    FollowFolder(bool),
    /// Start, change or stop keeping the output in a file.
    Record(Option<Plan>),
    Close,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum HostAnswer {
    Refuse,
    Once,
    Always,
}

pub struct HostQuestion {
    pub host: String,
    pub port: u16,
    pub algorithm: String,
    pub fingerprint: String,
    pub key: String,
    /// The fingerprint we had saved, when the server now shows another key.
    pub previous: Option<String>,
    pub answer: oneshot::Sender<HostAnswer>,
}

pub struct SecretQuestion {
    pub title: String,
    pub text: String,
    /// (label, is it shown while typing)
    pub fields: Vec<(String, bool)>,
    pub answer: oneshot::Sender<Option<Vec<String>>>,
}

pub enum Event {
    Status(String),
    Host(HostQuestion),
    Secret(SecretQuestion),
    /// Signed in with a password the person typed: offer to keep it in the vault.
    TypedPassword(String),
    /// The key exchange agreed with the server (again on every rekey).
    Kex(String),
    Connected,
    /// The terminal has something new to draw.
    Output,
    Folder(String),
    /// The output can't be kept in a file; the session goes on.
    RecordFailed(String),
    Sftp(SftpEvent),
    /// The session ended; the text says why when it wasn't a normal exit.
    Closed(Option<String>),
}

pub type Emit = Arc<dyn Fn(Event) + Send + Sync>;

/// Everything needed to connect, detached from the vault.
#[derive(Clone)]
pub struct Target {
    pub bookmark: Bookmark,
    pub jump: Option<Box<Target>>,
    pub known: Vec<KnownHost>,
    pub keepalive: bool,
    /// Signs the way in to servers that come from the company's Vault.
    pub company: Option<company::Session>,
    /// Keeps the output in a file from the start.
    pub record: Option<Plan>,
}

struct Client {
    host: String,
    port: u16,
    known: Vec<KnownHost>,
    emit: Emit,
}

impl client::Handler for Client {
    type Error = anyhow::Error;

    async fn kex_done(&mut self, _secret: Option<&[u8]>, names: &Names, _session: &mut client::Session) -> Result<()> {
        (self.emit)(Event::Kex(names.kex.as_ref().to_owned()));
        Ok(())
    }

    async fn check_server_key(&mut self, presented: &PublicKeyOrCertificate) -> Result<bool> {
        let key = presented.public_key();
        let text = key.to_openssh().context(tr!("chave do servidor ilegível", "unreadable server key"))?;
        // The comment isn't part of the key.
        let text = text.split_whitespace().take(2).collect::<Vec<_>>().join(" ");
        let saved = self.known.iter().find(|k| k.host == self.host && k.port == self.port);
        if saved.is_some_and(|k| k.key == text) {
            return Ok(true);
        }
        let previous = saved.map(|k| {
            russh::keys::PublicKey::from_openssh(&k.key)
                .map(|k| k.fingerprint(HashAlg::Sha256).to_string())
                .unwrap_or_else(|_| tr!("desconhecida", "unknown").into())
        });
        let (answer, wait) = oneshot::channel();
        (self.emit)(Event::Host(HostQuestion {
            host: self.host.clone(),
            port: self.port,
            algorithm: key.algorithm().to_string(),
            fingerprint: key.fingerprint(HashAlg::Sha256).to_string(),
            key: text,
            previous,
            answer,
        }));
        match wait.await.unwrap_or(HostAnswer::Refuse) {
            HostAnswer::Refuse => Err(anyhow!(tr!("a identidade do servidor não foi aceita", "the server identity was not accepted"))),
            HostAnswer::Once | HostAnswer::Always => Ok(true),
        }
    }
}

async fn ask(emit: &Emit, title: &str, text: &str, fields: Vec<(String, bool)>) -> Result<Vec<String>> {
    let (answer, wait) = oneshot::channel();
    emit(Event::Secret(SecretQuestion { title: title.into(), text: text.into(), fields, answer }));
    wait.await.ok().flatten().ok_or_else(|| anyhow!(tr!("conexão cancelada", "connection cancelled")))
}

type Session = Handle<Client>;

/// Key exchange methods, most preferred first: the post-quantum ones before any other, as in
/// OpenSSH. ML-KEM is what OpenSSH 10 offers; sntrup761 what OpenSSH 9.0 to 9.8 offer. A server
/// with neither gets a classic method, so every server still works.
pub const KEX_ORDER: &[kex::Name] = &[
    kex::MLKEM768X25519_SHA256,
    kex::SNTRUP761X25519_SHA512,
    kex::SNTRUP761X25519_SHA512_OPENSSH,
    kex::CURVE25519,
    kex::CURVE25519_PRE_RFC_8731,
    kex::ECDH_SHA2_NISTP256,
    kex::ECDH_SHA2_NISTP384,
    kex::ECDH_SHA2_NISTP521,
    kex::DH_GEX_SHA256,
    kex::DH_G16_SHA512,
    kex::DH_G18_SHA512,
    kex::DH_G14_SHA256,
    kex::EXTENSION_SUPPORT_AS_CLIENT,
    kex::EXTENSION_OPENSSH_STRICT_KEX_AS_CLIENT,
];

/// Whether a key exchange holds up against a future quantum computer.
pub fn post_quantum(kex: &str) -> bool {
    kex.starts_with("mlkem") || kex.starts_with("sntrup")
}

/// Connects and signs in. The jump host's own session is returned too: it must stay alive.
async fn connect(target: &Target, emit: &Emit) -> Result<Vec<Session>> {
    let b = &target.bookmark;
    let mut config = client::Config::default();
    config.preferred.kex = KEX_ORDER.into();
    config.keepalive_interval = target.keepalive.then_some(KEEPALIVE);
    config.nodelay = true;
    let config = Arc::new(config);
    let handler = Client {
        host: b.host.clone(),
        port: b.port,
        known: target.known.clone(),
        emit: emit.clone(),
    };
    let mut sessions = Vec::new();
    let mut session = if let Some(jump) = &target.jump {
        sessions = Box::pin(connect(jump, emit)).await.context(tr!("no servidor de salto", "on the jump host"))?;
        emit(Event::Status(trf!("Conectando a {} pelo servidor de salto…", "Connecting to {} through the jump host…", b.host)));
        let gateway = sessions.last().expect("a jump host always yields a session");
        let channel = tokio::time::timeout(
            CONNECT_TIMEOUT,
            gateway.channel_open_direct_tcpip(b.host.clone(), b.port as u32, "127.0.0.1", 0),
        )
        .await
        .map_err(|_| anyhow!(tr!("o servidor de salto não conseguiu chegar ao destino a tempo", "the jump host could not reach the destination in time")))?
        .context(tr!("o servidor de salto recusou a ligação com o destino", "the jump host refused the link to the destination"))?;
        client::connect_stream(config, channel.into_stream(), handler).await?
    } else {
        emit(Event::Status(trf!("Conectando a {}…", "Connecting to {}…", b.host)));
        let socket = tokio::time::timeout(
            CONNECT_TIMEOUT,
            tokio::net::TcpStream::connect((b.host.as_str(), b.port)),
        )
        .await
        .map_err(|_| {
            anyhow!(trf!(
                "o servidor não respondeu em {} segundos",
                "the server did not answer within {} seconds",
                CONNECT_TIMEOUT.as_secs()
            ))
        })?
        .context(tr!("não foi possível chegar ao servidor", "could not reach the server"))?;
        socket.set_nodelay(true).ok();
        client::connect_stream(config, socket, handler).await?
    };
    emit(Event::Status(trf!("Entrando em {}…", "Signing in to {}…", b.host)));
    sign_in(&mut session, target, emit).await?;
    sessions.push(session);
    Ok(sessions)
}

async fn sign_in(session: &mut Session, target: &Target, emit: &Emit) -> Result<()> {
    let b = &target.bookmark;
    let user = if b.user.trim().is_empty() {
        let text = trf!("Com qual usuário entrar em {}?", "Which username to sign in to {} with?", b.host);
        let label = tr!("Usuário", "Username");
        ask(emit, label, &text, vec![(label.into(), true)]).await?.remove(0)
    } else {
        b.user.trim().to_owned()
    };

    // Asks the server which methods it takes (and lets in those that need none).
    let mut methods = match session.authenticate_none(&user).await? {
        AuthResult::Success => return Ok(()),
        AuthResult::Failure { remaining_methods, .. } => remaining_methods,
    };

    if let Some(role) = &b.company {
        let company = target.company.clone().context(tr!("entre no Vault da empresa para usar este servidor", "sign in to the company's Vault to use this server"))?;
        emit(Event::Status(trf!("Pedindo ao Vault o acesso a {}…", "Asking the Vault for access to {}…", b.host)));
        match with_signed_key(session, company, role, &user).await? {
            AuthResult::Success => return Ok(()),
            // The server may still want something more, such as a one-time code.
            AuthResult::Failure { remaining_methods, partial_success: true } => methods = remaining_methods,
            AuthResult::Failure { .. } => bail!(
                "{}",
                trf!(
                    "o servidor não aceitou o acesso assinado pelo Vault; confira se ele confia na autoridade do Vault \
                     e se o usuário “{user}” existe nele",
                    "the server did not accept the access signed by the Vault; check that it trusts the Vault's \
                     authority and that the user “{user}” exists on it"
                )
            ),
        }
    }

    if b.auth == AuthKind::Key && !b.key_text.trim().is_empty() {
        match with_key(session, b, &user, emit).await? {
            AuthResult::Success => return Ok(()),
            AuthResult::Failure { remaining_methods, partial_success } => {
                methods = remaining_methods;
                if !partial_success {
                    emit(Event::Status(tr!("O servidor não aceitou a chave.", "The server did not accept the key.").into()));
                }
            }
        }
    }

    let mut saved = Some(b.password.clone()).filter(|p| !p.is_empty() && b.auth != AuthKind::Ask);
    let mut tries = 0;
    let mut note = "";
    while tries < PASSWORD_TRIES {
        if methods.contains(&MethodKind::Password) {
            let typed = saved.is_none();
            let password = match saved.take() {
                Some(p) => p,
                None => {
                    tries += 1;
                    let text = trf!("{note}Senha de {user} em {}:", "{note}Password for {user} on {}:", b.host);
                    let label = tr!("Senha", "Password");
                    ask(emit, label, &text, vec![(label.into(), false)]).await?.remove(0)
                }
            };
            match session.authenticate_password(&user, &password).await? {
                AuthResult::Success => {
                    if typed {
                        emit(Event::TypedPassword(password));
                    }
                    return Ok(());
                }
                AuthResult::Failure { remaining_methods, partial_success } => {
                    methods = remaining_methods;
                    if partial_success {
                        note = "";
                        continue;
                    }
                }
            }
        } else if methods.contains(&MethodKind::KeyboardInteractive) {
            let had_saved = saved.is_some();
            match keyboard_interactive(session, b, &user, &mut saved, note, emit).await? {
                Ok(()) => return Ok(()),
                Err(remaining) => methods = remaining,
            }
            if !had_saved {
                tries += 1;
            }
            saved = None;
        } else {
            break;
        }
        note = tr!("Senha incorreta. ", "Wrong password. ");
        if session.is_closed() {
            bail!(tr!("o servidor encerrou a conexão depois das tentativas de senha", "the server closed the connection after the password attempts"));
        }
    }
    let names: Vec<&str> = methods.iter().map(<&str>::from).collect();
    if names.is_empty() {
        bail!(tr!("o servidor recusou a entrada", "the server refused the sign-in"))
    }
    bail!("{}", trf!("o servidor recusou a entrada (ele aceita: {})", "the server refused the sign-in (it accepts: {})", names.join(", ")))
}

async fn with_key(session: &mut Session, b: &Bookmark, user: &str, emit: &Emit) -> Result<AuthResult> {
    let mut phrase = Some(b.passphrase.clone()).filter(|p| !p.is_empty());
    let mut tries = 0;
    let key = loop {
        match decode_secret_key(&b.key_text, phrase.as_deref()) {
            Ok(key) => break key,
            Err(e) => {
                let encrypted = matches!(e, russh::keys::Error::KeyIsEncrypted) || phrase.is_some();
                if !encrypted || tries == PASSWORD_TRIES {
                    return Err(anyhow!(e)).context(tr!("não foi possível ler a chave privada", "could not read the private key"));
                }
                let again = if phrase.is_some() { tr!("Frase incorreta. ", "Wrong passphrase. ") } else { "" };
                let text = trf!(
                    "{again}A chave “{}” é protegida por uma frase secreta:",
                    "{again}The key “{}” is protected by a passphrase:",
                    b.key_name
                );
                let fields = vec![(tr!("Frase secreta", "Passphrase").into(), false)];
                let title = tr!("Frase da chave", "Key passphrase");
                phrase = Some(ask(emit, title, &text, fields).await?.remove(0));
                tries += 1;
            }
        }
    };
    let hash = if key.algorithm().is_rsa() {
        // Servers that don't say what they support still take SHA-256 in practice.
        session.best_supported_rsa_hash().await?.unwrap_or(Some(HashAlg::Sha256))
    } else {
        None
    };
    let key = PrivateKeyWithHashAlg::new(Arc::new(key), hash);
    Ok(session.authenticate_publickey(user, key).await?)
}

/// Signs in with a key made for this connection alone, which the company's Vault signs.
async fn with_signed_key(
    session: &mut Session,
    company: company::Session,
    role: &str,
    user: &str,
) -> Result<AuthResult> {
    let seed = zeroize::Zeroizing::new(rand::random::<[u8; 32]>());
    let key: russh::keys::PrivateKey = russh::keys::ssh_key::private::Ed25519Keypair::from_seed(&seed).into();
    let public_key = key.public_key().to_openssh().context(tr!("não foi possível preparar a chave temporária", "could not prepare the temporary key"))?;
    let signed = {
        let (role, user) = (role.to_owned(), user.to_owned());
        company::off_thread(move || company.sign(&role, &user, &public_key)).await?
    };
    let certificate = russh::keys::Certificate::from_openssh(&signed).context(tr!("o Vault devolveu um acesso ilegível", "the Vault returned an unreadable access"))?;
    if !certificate.extensions().contains_key("permit-pty") {
        bail!(
            "{}",
            trf!(
                "a função “{role}” do Vault não permite abrir um terminal (falta a extensão permit-pty)",
                "the Vault role “{role}” does not allow opening a terminal (the permit-pty extension is missing)"
            )
        );
    }
    let key = PrivateKeyWithHashAlg::new(Arc::new(key), None);
    Ok(session.authenticate_openssh_cert(user, key, certificate).await?)
}

/// One round of keyboard-interactive (often used for one-time codes). The inner error carries
/// the methods still open.
async fn keyboard_interactive(
    session: &mut Session,
    b: &Bookmark,
    user: &str,
    saved: &mut Option<String>,
    note: &str,
    emit: &Emit,
) -> Result<std::result::Result<(), MethodSet>> {
    let mut reply = session.authenticate_keyboard_interactive_start(user, None).await?;
    let mut typed = None;
    loop {
        match reply {
            KeyboardInteractiveAuthResponse::Success => {
                if let Some(p) = typed {
                    emit(Event::TypedPassword(p));
                }
                return Ok(Ok(()));
            }
            KeyboardInteractiveAuthResponse::Failure { remaining_methods, .. } => {
                return Ok(Err(remaining_methods));
            }
            KeyboardInteractiveAuthResponse::InfoRequest { name, instructions, prompts } => {
                let is_password = prompts.len() == 1 && !prompts[0].echo && {
                    let p = prompts[0].prompt.to_lowercase();
                    p.contains("password") || p.contains("senha")
                };
                let answers = if prompts.is_empty() {
                    Vec::new()
                } else if let Some(p) = saved.take_if(|_| is_password) {
                    vec![p]
                } else {
                    let title = if name.trim().is_empty() { tr!("Senha", "Password") } else { name.trim() };
                    let text = trf!("{note}{user} em {}. {}", "{note}{user} on {}. {}", b.host, instructions.trim());
                    let fields = prompts
                        .iter()
                        .map(|p| (p.prompt.trim().trim_end_matches(':').to_owned(), p.echo))
                        .collect();
                    let answers = ask(emit, title, text.trim(), fields).await?;
                    if is_password {
                        typed = answers.first().cloned();
                    }
                    answers
                };
                reply = session.authenticate_keyboard_interactive_respond(answers).await?;
            }
        }
    }
}

/// Prints the login shell's folder each second while the connection lasts. The shell is the
/// process with a terminal under the same server process as this command.
const FOLLOW_SCRIPT: &str = r#"exec sh -c '
P=
for d in /proc/[0-9]*; do
  read -r s < $d/stat 2>/dev/null || continue
  r=${s##*) }; set -- $r
  [ "$2" = "$PPID" ] && [ "$5" != 0 ] && P=$d
done
[ -n "$P" ] || exit 1
while [ -d "$P" ] && [ -d "/proc/$PPID" ]; do readlink "$P/cwd" || exit 1; sleep 1; done'"#;

async fn follow_folder(session: &Session, emit: Emit) -> Result<()> {
    let mut channel = session.channel_open_session().await?;
    channel.exec(true, FOLLOW_SCRIPT).await?;
    let (mut pending, mut last) = (Vec::new(), String::new());
    while let Some(msg) = channel.wait().await {
        let ChannelMsg::Data { data } = msg else { continue };
        pending.extend_from_slice(&data);
        while let Some(end) = pending.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = pending.drain(..=end).collect();
            let folder = String::from_utf8_lossy(&line).trim_end().to_owned();
            if folder.starts_with('/') && folder != last {
                last = folder.clone();
                emit(Event::Folder(folder));
            }
        }
    }
    Ok(())
}

/// Runs the whole life of a connection. Ends with exactly one `Event::Closed`.
pub async fn run(
    target: Target,
    terminal: Arc<Mutex<Terminal>>,
    commands: mpsc::UnboundedReceiver<Command>,
    emit: Emit,
) {
    let result = drive(&target, terminal, commands, &emit).await;
    emit(Event::Closed(result.err().map(|e| describe(&e))));
}

/// The error and its causes in one line, without repeating itself.
pub fn describe(e: &anyhow::Error) -> String {
    let mut text = String::new();
    for cause in e.chain() {
        let cause = cause.to_string();
        if !text.contains(&cause) {
            if !text.is_empty() {
                text.push_str(": ");
            }
            text.push_str(&cause);
        }
    }
    text
}

/// Opens the file for a session's output, or tells why not.
pub(crate) fn record(plan: Option<Plan>, emit: &Emit) -> Option<Recorder> {
    let later = emit.clone();
    match Recorder::start(&plan?, move |why| later(Event::RecordFailed(why))) {
        Ok(recorder) => Some(recorder),
        Err(why) => {
            emit(Event::RecordFailed(why));
            None
        }
    }
}

async fn drive(
    target: &Target,
    terminal: Arc<Mutex<Terminal>>,
    mut commands: mpsc::UnboundedReceiver<Command>,
    emit: &Emit,
) -> Result<()> {
    // While connecting, only "close" and where to keep the output matter.
    let mut plan = target.record.clone();
    let sessions = {
        let connecting = connect(target, emit);
        tokio::pin!(connecting);
        loop {
            tokio::select! {
                done = &mut connecting => break done?,
                command = commands.recv() => match command {
                    None | Some(Command::Close) => return Ok(()),
                    Some(Command::Record(new)) => plan = new,
                    _ => {}
                },
            }
        }
    };
    let session = Arc::new(sessions);
    let main = session.last().expect("connect returns at least one session");

    let shell = main.channel_open_session().await.context(tr!("o servidor não abriu um terminal", "the server did not open a terminal"))?;
    let (cols, rows) = terminal.lock().unwrap().size();
    let modes = [(Pty::VERASE, 127), (Pty::ECHO, 1), (Pty::ICANON, 1), (Pty::ISIG, 1)];
    shell.request_pty(false, "xterm-256color", cols as u32, rows as u32, 0, 0, &modes).await?;
    shell.request_shell(true).await?;
    let mut recorder = record(plan, emit);
    emit(Event::Connected);
    if !target.bookmark.command.trim().is_empty() {
        shell.data_bytes(format!("{}\r", target.bookmark.command.trim()).into_bytes()).await?;
    }

    // The file browser has its own channel and task, so a slow listing never blocks typing.
    let (to_sftp, sftp_commands) = mpsc::unbounded_channel();
    let files = tokio::spawn(sftp_task(
        session.clone(),
        target.bookmark.remote_dir.clone(),
        sftp_commands,
        emit.clone(),
    ));
    let mut follower: Option<tokio::task::JoinHandle<()>> = None;

    let (mut output, input) = shell.split();
    // Typing goes through its own task: a full send window must not stop us from reading.
    let (to_shell, mut shell_input) = mpsc::unbounded_channel::<Command>();
    let writer = tokio::spawn(async move {
        while let Some(command) = shell_input.recv().await {
            let sent = match command {
                Command::Input(bytes) => input.data_bytes(bytes).await,
                Command::Resize(c, r) => input.window_change(c as u32, r as u32, 0, 0).await,
                _ => Ok(()),
            };
            if sent.is_err() {
                break;
            }
        }
    });

    let mut exited = false;
    let result = loop {
        tokio::select! {
            msg = output.wait() => match msg {
                Some(ChannelMsg::Data { data }) | Some(ChannelMsg::ExtendedData { data, .. }) => {
                    let width = {
                        let mut t = terminal.lock().unwrap();
                        t.feed(&data);
                        t.size().0
                    };
                    if let Some(r) = &recorder {
                        r.write(&data, width);
                    }
                    emit(Event::Output);
                }
                Some(ChannelMsg::Failure) => {
                    break Err(anyhow!(tr!("o servidor não permite abrir um terminal", "the server does not allow opening a terminal")))
                }
                Some(ChannelMsg::ExitStatus { .. } | ChannelMsg::ExitSignal { .. }) => exited = true,
                Some(ChannelMsg::Close) => break Ok(()),
                None if exited => break Ok(()),
                None => break Err(anyhow!(tr!("a conexão caiu", "the connection dropped"))),
                _ => {}
            },
            command = commands.recv() => match command {
                None | Some(Command::Close) => break Ok(()),
                Some(Command::Sftp(c)) => { to_sftp.send(c).ok(); }
                Some(Command::Record(plan)) => {
                    // The old file is finished before another begins.
                    drop(recorder.take());
                    recorder = record(plan, emit);
                }
                Some(Command::FollowFolder(on)) => {
                    if let Some(old) = follower.take() {
                        old.abort();
                    }
                    if on {
                        let (session, emit) = (session.clone(), emit.clone());
                        follower = Some(tokio::spawn(async move {
                            let main = session.last().expect("not empty");
                            follow_folder(main, emit).await.ok();
                        }));
                    }
                }
                Some(other) => { to_shell.send(other).ok(); }
            },
        }
    };
    for task in [Some(files), follower, Some(writer)].into_iter().flatten() {
        task.abort();
    }
    let _ = main.disconnect(russh::Disconnect::ByApplication, "", "").await;
    result
}

async fn sftp_task(
    session: Arc<Vec<Session>>,
    start: String,
    commands: mpsc::UnboundedReceiver<SftpCommand>,
    emit: Emit,
) {
    let send = {
        let emit = emit.clone();
        move |e| emit(Event::Sftp(e))
    };
    let opened = async {
        let channel = session.last().expect("not empty").channel_open_session().await?;
        channel.request_subsystem(true, "sftp").await?;
        sftp::open(channel.into_stream()).await
    }
    .await;
    match opened {
        Ok(client) => sftp::serve(client, start, false, commands, Arc::new(send)).await,
        Err(e) => send(SftpEvent::Unavailable(describe(&e))),
    }
}
