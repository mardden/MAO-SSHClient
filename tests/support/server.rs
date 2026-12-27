//! A small SSH + SFTP server that lives inside the tests. It listens on this computer only, has a
//! pretend shell and serves files from one temporary folder.

use std::borrow::Cow;
use std::collections::HashMap;
use std::io::{Read as _, Seek as _, SeekFrom, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use russh::keys::PrivateKey;
use russh::server::{self, Auth, ChannelOpenHandle, Msg, Response, Session, VerifiedPublicKey};
use russh::{Channel, ChannelId, MethodKind, MethodSet, Pty};
use russh_sftp::protocol::{
    Attrs, Data, File, FileAttributes, Handle, Name, OpenFlags, SftpHandle, SftpString, Status, StatusCode,
};
use russh_sftp::server::StatusReply;

#[derive(Clone, Default)]
pub struct Login {
    /// The pretend shell speaks English, for the video in that language.
    pub english: bool,
    pub password: Option<String>,
    pub public_key: Option<russh::keys::PublicKey>,
    /// Takes user certificates signed by this key.
    pub authority: Option<russh::keys::PublicKey>,
    /// Keyboard-interactive: question and the right answer.
    pub question: Option<(String, String)>,
    /// Key exchange methods this server offers; None: the library's own list.
    pub kex: Option<Vec<russh::kex::Name>>,
}

#[derive(Default)]
pub struct Seen {
    pub lines: Vec<String>,
    pub sizes: Vec<(u32, u32)>,
    pub tunnels: usize,
}

pub struct TestServer {
    pub port: u16,
    pub seen: Arc<Mutex<Seen>>,
    pub key: String,
}

/// Any key works for a test server; its seed is random each run.
pub fn new_key() -> PrivateKey {
    let seed: [u8; 32] = rand::random();
    russh::keys::ssh_key::private::Ed25519Keypair::from_seed(&seed).into()
}

pub async fn start(root: PathBuf, login: Login, name: &str) -> TestServer {
    let host_key = new_key();
    let key = host_key.public_key().to_openssh().unwrap();
    let mut config = server::Config::default();
    config.keys = vec![host_key];
    if let Some(kex) = &login.kex {
        config.preferred.kex = kex.clone().into();
    }
    config.auth_rejection_time = Duration::from_millis(20);
    config.auth_rejection_time_initial = Some(Duration::ZERO);
    let config = Arc::new(config);
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(Seen::default()));
    let (log, name) = (seen.clone(), name.to_owned());
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            socket.set_nodelay(true).ok();
            let client = Client {
                root: root.clone(),
                login: login.clone(),
                name: name.clone(),
                seen: log.clone(),
                channels: HashMap::new(),
                line: String::new(),
                shell: None,
            };
            let config = config.clone();
            tokio::spawn(async move {
                if let Ok(session) = server::run_stream(config, socket, client).await {
                    session.await.ok();
                }
            });
        }
    });
    TestServer { port, seen, key }
}

struct Client {
    root: PathBuf,
    login: Login,
    name: String,
    seen: Arc<Mutex<Seen>>,
    channels: HashMap<ChannelId, Channel<Msg>>,
    line: String,
    shell: Option<ChannelId>,
}

impl Client {
    fn refuse(&self) -> Auth {
        let mut methods = MethodSet::empty();
        if self.login.password.is_some() {
            methods.push(MethodKind::Password);
        }
        if self.login.public_key.is_some() || self.login.authority.is_some() {
            methods.push(MethodKind::PublicKey);
        }
        if self.login.question.is_some() {
            methods.push(MethodKind::KeyboardInteractive);
        }
        Auth::Reject { proceed_with_methods: Some(methods), partial_success: false }
    }

    fn prompt(&self) -> String {
        format!("\x1b[1;32mana@{}\x1b[0m:\x1b[1;34m~\x1b[0m$ ", self.name)
    }

    /// What the pretend shell prints for one line.
    fn answer(&self, line: &str) -> String {
        let english = self.login.english;
        match line.trim() {
            "ls" if english => "\x1b[1;34mprojects\x1b[0m  \x1b[1;34mphotos\x1b[0m  readme.txt  \x1b[1;32mbackup.sh\x1b[0m\r\n".into(),
            "df -h" if english => "Filesystem      Size  Used Avail Use% Mounted on\r\n\
                        /dev/sda1        40G   17G   21G  \x1b[33m45%\x1b[0m /\r\n\
                        /dev/sdb1       200G  181G   19G  \x1b[31m91%\x1b[0m /data\r\n"
                .into(),
            "" => String::new(),
            "tamanho" => {
                let (c, r) = *self.seen.lock().unwrap().sizes.last().unwrap();
                format!("{c}x{r}\r\n")
            }
            "ls" => "\x1b[1;34mprojetos\x1b[0m  \x1b[1;34msite\x1b[0m  leia-me.txt  \x1b[1;32mbackup.sh\x1b[0m\r\n".into(),
            "uptime" => " 10:42:17 up 41 days,  3:12,  1 user,  load average: 0.08, 0.05, 0.01\r\n".into(),
            "df -h" => "Sist. Arq.      Tam. Usado Disp. Uso% Montado em\r\n\
                        /dev/sda1        40G   17G   21G  \x1b[33m45%\x1b[0m /\r\n\
                        /dev/sdb1       200G  181G   19G  \x1b[31m91%\x1b[0m /dados\r\n"
                .into(),
            other => match other.strip_prefix("echo ") {
                Some(text) => format!("{text}\r\n"),
                None => format!("{other}: comando não encontrado\r\n"),
            },
        }
    }
}

impl server::Handler for Client {
    type Error = russh::Error;

    async fn auth_none(&mut self, _: &str) -> Result<Auth, Self::Error> {
        Ok(self.refuse())
    }

    async fn auth_password(&mut self, _: &str, password: &str) -> Result<Auth, Self::Error> {
        Ok(if self.login.password.as_deref() == Some(password) { Auth::Accept } else { self.refuse() })
    }

    async fn auth_publickey(&mut self, _: &str, key: VerifiedPublicKey<'_>) -> Result<Auth, Self::Error> {
        let ours = self.login.public_key.as_ref().map(|k| k.key_data());
        Ok(if ours == Some(key.public_key.key_data()) { Auth::Accept } else { self.refuse() })
    }

    /// The library already checked the signature and the dates.
    async fn auth_openssh_certificate(&mut self, user: &str, cert: &russh::keys::Certificate) -> Result<Auth, Self::Error> {
        let ours = self.login.authority.as_ref().map(|k| k.key_data()) == Some(cert.signature_key());
        Ok(if ours && cert.valid_principals().iter().any(|p| p == user) { Auth::Accept } else { self.refuse() })
    }

    async fn auth_keyboard_interactive<'a>(
        &mut self,
        _: &str,
        _: &str,
        response: Option<Response<'a>>,
    ) -> Result<Auth, Self::Error> {
        let Some((question, right)) = self.login.question.clone() else { return Ok(self.refuse()) };
        if let Some(mut given) = response {
            let given = given.next().unwrap_or_default();
            return Ok(if &given[..] == right.as_bytes() { Auth::Accept } else { self.refuse() });
        }
        Ok(Auth::Partial {
            name: "".into(),
            instructions: "".into(),
            prompts: Cow::Owned(vec![(question.into(), false)]),
        })
    }

    async fn channel_open_session(
        &mut self,
        channel: Channel<Msg>,
        reply: ChannelOpenHandle,
        _: &mut Session,
    ) -> Result<(), Self::Error> {
        self.channels.insert(channel.id(), channel);
        reply.accept().await;
        Ok(())
    }

    async fn channel_open_direct_tcpip(
        &mut self,
        channel: Channel<Msg>,
        host: &str,
        port: u32,
        _: &str,
        _: u32,
        reply: ChannelOpenHandle,
        _: &mut Session,
    ) -> Result<(), Self::Error> {
        self.seen.lock().unwrap().tunnels += 1;
        let host = host.to_owned();
        reply.accept().await;
        tokio::spawn(async move {
            if let Ok(mut out) = tokio::net::TcpStream::connect((host.as_str(), port as u16)).await {
                tokio::io::copy_bidirectional(&mut channel.into_stream(), &mut out).await.ok();
            }
        });
        Ok(())
    }

    async fn pty_request(
        &mut self,
        channel: ChannelId,
        _: &str,
        cols: u32,
        rows: u32,
        _: u32,
        _: u32,
        _: &[(Pty, u32)],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.seen.lock().unwrap().sizes.push((cols, rows));
        session.channel_success(channel)
    }

    async fn window_change_request(
        &mut self,
        _: ChannelId,
        cols: u32,
        rows: u32,
        _: u32,
        _: u32,
        _: &mut Session,
    ) -> Result<(), Self::Error> {
        self.seen.lock().unwrap().sizes.push((cols, rows));
        Ok(())
    }

    async fn shell_request(&mut self, channel: ChannelId, session: &mut Session) -> Result<(), Self::Error> {
        self.shell = Some(channel);
        session.channel_success(channel)?;
        let welcome = if self.login.english { "Welcome to the test server" } else { "Bem-vindo ao servidor de teste" };
        let hello = format!("{welcome} \x1b[1m{}\x1b[0m\r\n\r\n{}", self.name, self.prompt());
        session.data(channel, hello.into_bytes())
    }

    async fn exec_request(&mut self, channel: ChannelId, _: &[u8], session: &mut Session) -> Result<(), Self::Error> {
        // The only command the program runs this way is the one that follows the shell's folder.
        session.channel_success(channel)?;
        session.data(channel, b"/home/ana/projetos\n".to_vec())
    }

    async fn subsystem_request(
        &mut self,
        id: ChannelId,
        name: &str,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        if name != "sftp" {
            return session.channel_failure(id);
        }
        session.channel_success(id)?;
        let channel = self.channels.remove(&id).expect("opened before");
        let files = Files { root: self.root.clone(), open: HashMap::new(), next: 0 };
        russh_sftp::server::run(channel.into_stream(), files).await;
        Ok(())
    }

    async fn data(&mut self, channel: ChannelId, data: &[u8], session: &mut Session) -> Result<(), Self::Error> {
        // File transfers and tunnels arrive here too; only the shell is typed into.
        if self.shell != Some(channel) {
            return Ok(());
        }
        for c in String::from_utf8_lossy(data).chars() {
            match c {
                '\r' => {
                    let line = std::mem::take(&mut self.line);
                    self.seen.lock().unwrap().lines.push(line.clone());
                    session.data(channel, b"\r\n".to_vec())?;
                    if line.trim() == "exit" {
                        session.exit_status_request(channel, 0)?;
                        session.close(channel)?;
                        return Ok(());
                    }
                    let out = self.answer(&line) + &self.prompt();
                    session.data(channel, out.into_bytes())?;
                }
                '\x7f' => {
                    if self.line.pop().is_some() {
                        session.data(channel, b"\x08 \x08".to_vec())?;
                    }
                }
                c if !c.is_control() => {
                    self.line.push(c);
                    session.data(channel, c.to_string().into_bytes())?;
                }
                _ => {}
            }
        }
        Ok(())
    }
}

enum Open {
    File(std::fs::File),
    Folder(Vec<File>),
}

struct Files {
    root: PathBuf,
    open: HashMap<Vec<u8>, Open>,
    next: u64,
}

const HOME: &str = "/home/ana";

/// "." and relative names start at the pretend home; ".." never leaves the root.
fn absolute(path: &SftpString) -> String {
    let path = path.to_string();
    let full = if path.starts_with('/') { path } else { format!("{HOME}/{path}") };
    let mut parts: Vec<&str> = Vec::new();
    for part in full.split('/') {
        match part {
            "" | "." => {}
            ".." => drop(parts.pop()),
            p => parts.push(p),
        }
    }
    format!("/{}", parts.join("/"))
}

fn failure(e: std::io::Error) -> StatusReply {
    StatusReply::new(match e.kind() {
        std::io::ErrorKind::NotFound => StatusCode::NoSuchFile,
        std::io::ErrorKind::PermissionDenied => StatusCode::PermissionDenied,
        _ => StatusCode::Failure,
    })
}

fn ok(id: u32) -> Status {
    Status { id, status_code: StatusCode::Ok, error_message: "Ok".into(), language_tag: "en".into() }
}

fn attributes(path: &Path) -> std::io::Result<FileAttributes> {
    let meta = std::fs::symlink_metadata(path)?;
    let mut a = FileAttributes::from(&meta);
    a.permissions = Some(if meta.is_dir() { 0o40755 } else { 0o100644 });
    (a.uid, a.gid) = (Some(1000), Some(1000));
    Ok(a)
}

impl Files {
    fn local(&self, path: &SftpString) -> PathBuf {
        self.root.join(absolute(path).trim_start_matches('/'))
    }
    fn keep(&mut self, id: u32, open: Open) -> Handle {
        self.next += 1;
        let name = self.next.to_string();
        self.open.insert(name.clone().into_bytes(), open);
        Handle { id, handle: name.into() }
    }
    fn file(&mut self, handle: &SftpHandle) -> Result<&mut std::fs::File, StatusReply> {
        match self.open.get_mut(handle.as_bytes()) {
            Some(Open::File(f)) => Ok(f),
            _ => Err(StatusReply::new(StatusCode::Failure)),
        }
    }
}

impl russh_sftp::server::Handler for Files {
    type Error = StatusReply;

    fn unimplemented(&self) -> StatusReply {
        StatusReply::new(StatusCode::OpUnsupported)
    }

    async fn open(&mut self, id: u32, name: SftpString, flags: OpenFlags, _: FileAttributes) -> Result<Handle, StatusReply> {
        let file = std::fs::OpenOptions::from(flags).open(self.local(&name)).map_err(failure)?;
        Ok(self.keep(id, Open::File(file)))
    }

    async fn close(&mut self, id: u32, handle: SftpHandle) -> Result<Status, StatusReply> {
        self.open.remove(handle.as_bytes());
        Ok(ok(id))
    }

    async fn read(&mut self, id: u32, handle: SftpHandle, offset: u64, len: u32) -> Result<Data, StatusReply> {
        let file = self.file(&handle)?;
        file.seek(SeekFrom::Start(offset)).map_err(failure)?;
        let mut data = Vec::new();
        file.take(len as u64).read_to_end(&mut data).map_err(failure)?;
        if data.is_empty() {
            return Err(StatusReply::new(StatusCode::Eof));
        }
        Ok(Data { id, data })
    }

    async fn write(&mut self, id: u32, handle: SftpHandle, offset: u64, data: Vec<u8>) -> Result<Status, StatusReply> {
        let file = self.file(&handle)?;
        file.seek(SeekFrom::Start(offset)).map_err(failure)?;
        file.write_all(&data).map_err(failure)?;
        Ok(ok(id))
    }

    async fn lstat(&mut self, id: u32, path: SftpString) -> Result<Attrs, StatusReply> {
        Ok(Attrs { id, attrs: attributes(&self.local(&path)).map_err(failure)? })
    }

    async fn stat(&mut self, id: u32, path: SftpString) -> Result<Attrs, StatusReply> {
        self.lstat(id, path).await
    }

    async fn fstat(&mut self, id: u32, handle: SftpHandle) -> Result<Attrs, StatusReply> {
        let meta = self.file(&handle)?.metadata().map_err(failure)?;
        Ok(Attrs { id, attrs: FileAttributes::from(&meta) })
    }

    async fn setstat(&mut self, id: u32, path: SftpString, attrs: FileAttributes) -> Result<Status, StatusReply> {
        if let Ok(when) = attrs.modified() {
            let file = std::fs::OpenOptions::new().write(true).open(self.local(&path)).map_err(failure)?;
            file.set_modified(when).map_err(failure)?;
        }
        Ok(ok(id))
    }

    async fn opendir(&mut self, id: u32, path: SftpString) -> Result<Handle, StatusReply> {
        let mut files = vec![File::dummy("."), File::dummy("..")];
        for e in std::fs::read_dir(self.local(&path)).map_err(failure)? {
            let e = e.map_err(failure)?;
            let attrs = attributes(&e.path()).map_err(failure)?;
            files.push(File::new(e.file_name().to_string_lossy().into_owned(), attrs));
        }
        Ok(self.keep(id, Open::Folder(files)))
    }

    async fn readdir(&mut self, id: u32, handle: SftpHandle) -> Result<Name, StatusReply> {
        match self.open.get_mut(handle.as_bytes()) {
            Some(Open::Folder(files)) if !files.is_empty() => Ok(Name { id, files: std::mem::take(files) }),
            Some(Open::Folder(_)) => Err(StatusReply::new(StatusCode::Eof)),
            _ => Err(StatusReply::new(StatusCode::Failure)),
        }
    }

    async fn remove(&mut self, id: u32, path: SftpString) -> Result<Status, StatusReply> {
        std::fs::remove_file(self.local(&path)).map_err(failure).map(|()| ok(id))
    }

    async fn mkdir(&mut self, id: u32, path: SftpString, _: FileAttributes) -> Result<Status, StatusReply> {
        std::fs::create_dir(self.local(&path)).map_err(failure).map(|()| ok(id))
    }

    async fn rmdir(&mut self, id: u32, path: SftpString) -> Result<Status, StatusReply> {
        std::fs::remove_dir(self.local(&path)).map_err(failure).map(|()| ok(id))
    }

    async fn realpath(&mut self, id: u32, path: SftpString) -> Result<Name, StatusReply> {
        Ok(Name { id, files: vec![File::dummy(absolute(&path))] })
    }

    async fn rename(&mut self, id: u32, from: SftpString, to: SftpString) -> Result<Status, StatusReply> {
        std::fs::rename(self.local(&from), self.local(&to)).map_err(failure).map(|()| ok(id))
    }
}
