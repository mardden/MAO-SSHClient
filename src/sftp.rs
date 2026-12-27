//! The remote file browser: listing, uploading, downloading and changing files over SFTP.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{anyhow, bail, Context as _, Result};
use russh_sftp::client::{Config, SftpSession};
use russh_sftp::protocol::{FileAttributes, FileType, SftpString};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{mpsc, oneshot, Semaphore};

/// From the original's defaults: 32 requests in flight.
const PIPELINE: usize = 32;
const COPY_BUFFER: usize = 256 * 1024;
const PARALLEL_TRANSFERS: usize = 2;
const MAX_DEPTH: usize = 64;

pub type RemotePath = SftpString;

#[derive(Clone, Debug)]
pub struct Entry {
    /// The name exactly as the server keeps it, which may not be valid text.
    pub raw: RemotePath,
    pub name: String,
    pub is_dir: bool,
    pub is_link: bool,
    pub size: u64,
    pub modified: Option<u32>,
    pub owner: String,
    pub group: String,
    pub access: String,
}

pub enum SftpCommand {
    List(RemotePath),
    /// Double-click: enters folders (also through links); files are reported back.
    Enter(RemotePath),
    Download { files: Vec<RemotePath>, to: PathBuf, keep_dates: bool },
    /// Downloads one file to a private temporary folder, to be opened locally.
    Fetch { file: RemotePath, to: PathBuf },
    Upload { files: Vec<PathBuf>, to: RemotePath, keep_dates: bool },
    /// Sends an edited file back over the original.
    Replace { file: PathBuf, to: RemotePath },
    NewFolder(RemotePath),
    NewFile(RemotePath),
    Rename(RemotePath, RemotePath),
    Delete(Vec<RemotePath>),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Overwrite {
    Yes,
    Skip,
    YesToAll,
    SkipAll,
}

pub struct Conflict {
    pub name: String,
    pub answer: oneshot::Sender<Overwrite>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum TransferState {
    Waiting,
    Running,
    Done,
    Cancelled,
    Failed(String),
}

/// Shared between the transfer and the screen.
pub struct Transfer {
    pub upload: bool,
    pub label: String,
    pub done: AtomicU64,
    pub total: AtomicU64,
    pub cancel: AtomicBool,
    pub state: Mutex<TransferState>,
}

impl Transfer {
    pub fn state(&self) -> TransferState {
        self.state.lock().unwrap().clone()
    }
    pub fn active(&self) -> bool {
        matches!(self.state(), TransferState::Waiting | TransferState::Running)
    }
}

pub enum SftpEvent {
    Unavailable(String),
    Listing { path: RemotePath, entries: Vec<Entry> },
    IsFile(RemotePath),
    Fetched { file: RemotePath, local: PathBuf },
    Started(Arc<Transfer>),
    Progress,
    Conflict(Conflict),
    /// Something changed in this folder.
    Changed(RemotePath),
    Failed(String),
}

type Emit = Arc<dyn Fn(SftpEvent) + Send + Sync>;

pub async fn open<S>(stream: S) -> Result<SftpSession>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let config = Config {
        max_concurrent_reads: PIPELINE,
        max_concurrent_writes: PIPELINE,
        request_timeout_secs: 30,
        ..Default::default()
    };
    SftpSession::new_with_config(stream, config)
        .await
        .context(tr!("o servidor não oferece transferência de arquivos (SFTP)", "the server does not offer file transfer (SFTP)"))
}

pub fn parent(path: &RemotePath) -> RemotePath {
    let bytes = path.as_bytes();
    let trimmed = bytes.strip_suffix(b"/").unwrap_or(bytes);
    match trimmed.iter().rposition(|b| *b == b'/') {
        None | Some(0) => SftpString::from("/"),
        Some(i) => SftpString::from(&trimmed[..i]),
    }
}

pub fn file_name(path: &RemotePath) -> RemotePath {
    let bytes = path.as_bytes();
    let trimmed = bytes.strip_suffix(b"/").unwrap_or(bytes);
    let start = trimmed.iter().rposition(|b| *b == b'/').map_or(0, |i| i + 1);
    SftpString::from(&trimmed[start..])
}

pub fn join(folder: &RemotePath, name: &[u8]) -> RemotePath {
    let mut bytes = folder.as_bytes().to_vec();
    if !bytes.ends_with(b"/") {
        bytes.push(b'/');
    }
    bytes.extend_from_slice(name);
    SftpString::from(&bytes[..])
}

/// A name from the server made safe to create on this computer: it can never leave the chosen
/// folder, and characters Windows refuses are replaced.
/// Creates the file a download is written to before it gets its real name: "name.parcial", or
/// "name.2.parcial" and so on when that one already exists. Never opens a file that was there.
async fn new_partial(local: &Path) -> Result<(PathBuf, tokio::fs::File)> {
    for n in 1..=100 {
        let mut partial = local.as_os_str().to_owned();
        if n > 1 {
            partial.push(format!(".{n}"));
        }
        partial.push(".parcial");
        let partial = PathBuf::from(partial);
        match tokio::fs::OpenOptions::new().write(true).create_new(true).open(&partial).await {
            Ok(file) => return Ok((partial, file)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.into()),
        }
    }
    bail!(tr!("há arquivos .parcial demais nesta pasta", "there are too many .parcial files in this folder"))
}

pub fn local_name(remote: &RemotePath) -> Result<String> {
    let name = String::from_utf8_lossy(remote.as_bytes()).into_owned();
    if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\0']) {
        bail!("{}", trf!("nome de arquivo inválido enviado pelo servidor: {name:?}", "invalid file name sent by the server: {name:?}"));
    }
    if cfg!(windows) {
        let clean: String = name
            .chars()
            .map(|c| if c.is_control() || "<>:\"\\|?*".contains(c) { '_' } else { c })
            .collect();
        let clean = clean.trim_end_matches(['.', ' ']);
        let stem = clean.split('.').next().unwrap_or("").trim_end().to_uppercase();
        let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
            || (stem.len() == 4
                && (stem.starts_with("COM") || stem.starts_with("LPT"))
                && stem.ends_with(|c: char| c.is_ascii_digit()));
        if clean.is_empty() || reserved {
            return Ok(format!("_{clean}"));
        }
        return Ok(clean.to_owned());
    }
    Ok(name)
}

struct Context {
    sftp: SftpSession,
    /// The files are of this computer: what is sent may be the very file it would replace.
    here: bool,
    emit: Emit,
    slots: Semaphore,
}

pub async fn serve(
    sftp: SftpSession,
    start: String,
    here: bool,
    mut commands: mpsc::UnboundedReceiver<SftpCommand>,
    emit: Emit,
) {
    let cx = Arc::new(Context { sftp, here, emit, slots: Semaphore::new(PARALLEL_TRANSFERS) });
    let mut jobs = tokio::task::JoinSet::new();
    let first = if start.trim().is_empty() { "." } else { start.trim() };
    let mut opened = cx.list(SftpString::from(first)).await;
    if opened.is_err() && first != "." {
        let text = trf!(
            "A pasta inicial “{first}” não abriu; mostrando a pasta do usuário.",
            "The starting folder “{first}” did not open; showing the user's folder."
        );
        (cx.emit)(SftpEvent::Failed(text));
        opened = cx.list(SftpString::from(".")).await;
    }
    cx.report(opened);
    loop {
        let command = tokio::select! {
            c = commands.recv() => match c { Some(c) => c, None => break },
            Some(_) = jobs.join_next() => continue,
        };
        let cx = cx.clone();
        match command {
            SftpCommand::Download { .. }
            | SftpCommand::Upload { .. }
            | SftpCommand::Fetch { .. }
            | SftpCommand::Replace { .. }
            | SftpCommand::Delete(_) => {
                jobs.spawn(async move { cx.report(cx.job(command).await) });
            }
            quick => cx.report(cx.quick(quick).await),
        }
    }
}

impl Context {
    fn report(&self, result: Result<()>) {
        if let Err(e) = result {
            (self.emit)(SftpEvent::Failed(crate::ssh::describe(&e)));
        }
    }

    async fn list(&self, path: RemotePath) -> Result<()> {
        let path: RemotePath =
            self.sftp.canonicalize(path).await.context(tr!("pasta não encontrada", "folder not found"))?.into();
        let entries = self
            .entries(&path)
            .await
            .with_context(|| trf!("não foi possível abrir {path}", "could not open {path}"))?;
        (self.emit)(SftpEvent::Listing { path, entries });
        Ok(())
    }

    async fn entries(&self, path: &RemotePath) -> Result<Vec<Entry>> {
        let mut entries: Vec<Entry> = self
            .sftp
            .read_dir(path.clone())
            .await?
            .map(|e| {
                let (raw, meta): (RemotePath, _) = (e.file_name().into(), e.metadata());
                Entry {
                    name: raw.to_string(),
                    raw,
                    is_dir: e.file_type() == FileType::Dir,
                    is_link: e.file_type() == FileType::Symlink,
                    size: meta.size.unwrap_or(0),
                    modified: meta.mtime,
                    owner: meta.uid.map(|v| v.to_string()).unwrap_or_default(),
                    group: meta.gid.map(|v| v.to_string()).unwrap_or_default(),
                    // Not every place tells who may do what.
                    access: if meta.uid.is_none() && meta.permissions.unwrap_or(0) & 0o7777 == 0 {
                        String::new()
                    } else {
                        meta.permissions().to_string()
                    },
                }
            })
            .filter(|e| e.name != "." && e.name != "..")
            .collect();
        entries.sort_by_key(|e| (!e.is_dir, e.name.to_lowercase()));
        Ok(entries)
    }

    async fn quick(&self, command: SftpCommand) -> Result<()> {
        let changed = match command {
            SftpCommand::List(path) => return self.list(path).await,
            SftpCommand::Enter(path) => {
                let meta = self.sftp.metadata(path.clone()).await.context(tr!("não foi possível abrir", "could not open"))?;
                if meta.is_dir() {
                    return self.list(path).await;
                }
                if !meta.is_regular() {
                    bail!("{}", trf!("{} não é um arquivo comum e não pode ser aberto", "{} is not a regular file and cannot be opened", file_name(&path)));
                }
                (self.emit)(SftpEvent::IsFile(path));
                return Ok(());
            }
            SftpCommand::NewFolder(path) => {
                self.sftp.create_dir(path.clone()).await.context(tr!("a pasta não foi criada", "the folder was not created"))?;
                path
            }
            SftpCommand::NewFile(path) => {
                if self.sftp.symlink_metadata(path.clone()).await.is_ok() {
                    bail!("{}", trf!("já existe {} nesta pasta", "{} already exists in this folder", file_name(&path)));
                }
                let file = self.sftp.create(path.clone()).await.context(tr!("o arquivo não foi criado", "the file was not created"))?;
                file.close().await?;
                path
            }
            SftpCommand::Rename(from, to) => {
                if self.sftp.symlink_metadata(to.clone()).await.is_ok() {
                    bail!("{}", trf!("já existe {} nesta pasta", "{} already exists in this folder", file_name(&to)));
                }
                self.sftp.rename(from, to.clone()).await.context(tr!("não foi possível renomear", "could not rename"))?;
                to
            }
            _ => unreachable!("long jobs go through job()"),
        };
        (self.emit)(SftpEvent::Changed(parent(&changed)));
        Ok(())
    }

    async fn job(&self, command: SftpCommand) -> Result<()> {
        match command {
            SftpCommand::Delete(files) => {
                let folder = files.first().map(parent);
                let mut result = Ok(());
                for file in files {
                    result = self
                        .delete(&file)
                        .await
                        .with_context(|| trf!("não foi possível apagar {}", "could not delete {}", file_name(&file)));
                    if result.is_err() {
                        break;
                    }
                }
                if let Some(folder) = folder {
                    (self.emit)(SftpEvent::Changed(folder));
                }
                result
            }
            SftpCommand::Download { files, to, keep_dates } => {
                let label = label(files.iter().map(|f| file_name(f).to_string()));
                self.transfer(false, label, |t| async move {
                    self.download(&files, &to, keep_dates, false, &t).await
                })
                .await;
                Ok(())
            }
            SftpCommand::Fetch { file, to } => {
                let local = to.join(local_name(&file_name(&file))?);
                let (files, label) = ([file.clone()], file_name(&file).to_string());
                let done = self
                    .transfer(false, label, |t| async move {
                        self.download(&files, &to, false, true, &t).await
                    })
                    .await;
                if done {
                    (self.emit)(SftpEvent::Fetched { file, local });
                }
                Ok(())
            }
            SftpCommand::Upload { files, to, keep_dates } => {
                let names = files.iter().filter_map(|f| f.file_name());
                let label = label(names.map(|n| n.to_string_lossy().into_owned()));
                let target = to.clone();
                self.transfer(true, label, |t| async move {
                    self.upload(&files, &target, keep_dates, &t).await
                })
                .await;
                (self.emit)(SftpEvent::Changed(to));
                Ok(())
            }
            SftpCommand::Replace { file, to } => {
                let (label, target) = (file_name(&to).to_string(), to.clone());
                self.transfer(true, label, |t| async move {
                    let size = tokio::fs::metadata(&file).await?.len();
                    t.total.store(size, Ordering::Relaxed);
                    self.send_file(&file, &target, false, &t).await
                })
                .await;
                (self.emit)(SftpEvent::Changed(parent(&to)));
                Ok(())
            }
            _ => unreachable!("quick commands go through quick()"),
        }
    }

    /// Deletes a file, link or whole folder. Links are removed, never followed.
    async fn delete(&self, path: &RemotePath) -> Result<()> {
        let mut pending = vec![(path.clone(), false)];
        while let Some((path, emptied)) = pending.pop() {
            if emptied {
                self.sftp.remove_dir(path).await?;
            } else if self.sftp.symlink_metadata(path.clone()).await?.is_dir() {
                pending.push((path.clone(), true));
                for e in self.entries(&path).await? {
                    pending.push((join(&path, e.raw.as_bytes()), false));
                }
            } else {
                self.sftp.remove_file(path).await?;
            }
        }
        Ok(())
    }

    /// Shows a transfer while `work` runs. True when it finished completely.
    async fn transfer<F, Fut>(&self, upload: bool, label: String, work: F) -> bool
    where
        F: FnOnce(Arc<Transfer>) -> Fut,
        Fut: std::future::Future<Output = Result<()>>,
    {
        let t = Arc::new(Transfer {
            upload,
            label,
            done: AtomicU64::new(0),
            total: AtomicU64::new(0),
            cancel: AtomicBool::new(false),
            state: Mutex::new(TransferState::Waiting),
        });
        (self.emit)(SftpEvent::Started(t.clone()));
        let _slot = self.slots.acquire().await;
        let result = if t.cancel.load(Ordering::Relaxed) {
            Err(anyhow!(tr!("cancelada", "cancelled")))
        } else {
            *t.state.lock().unwrap() = TransferState::Running;
            work(t.clone()).await
        };
        let finished = result.is_ok();
        *t.state.lock().unwrap() = match result {
            Ok(()) => TransferState::Done,
            Err(_) if t.cancel.load(Ordering::Relaxed) => TransferState::Cancelled,
            Err(e) => TransferState::Failed(crate::ssh::describe(&e)),
        };
        (self.emit)(SftpEvent::Progress);
        finished
    }

    async fn may_write(&self, name: &str, all: &mut Option<bool>) -> Result<bool> {
        if let Some(answer) = all {
            return Ok(*answer);
        }
        let (answer, wait) = oneshot::channel();
        (self.emit)(SftpEvent::Conflict(Conflict { name: name.to_owned(), answer }));
        Ok(match wait.await.unwrap_or(Overwrite::Skip) {
            Overwrite::Yes => true,
            Overwrite::Skip => false,
            Overwrite::YesToAll => *all.insert(true),
            Overwrite::SkipAll => *all.insert(false),
        })
    }

    async fn download(
        &self,
        files: &[RemotePath],
        to: &Path,
        keep_dates: bool,
        replace: bool,
        t: &Transfer,
    ) -> Result<()> {
        // First find out what there is, so the progress bar is honest.
        let mut plan: Vec<(RemotePath, PathBuf, FileAttributes)> = Vec::new();
        let mut folders = Vec::new();
        let mut queue: VecDeque<(RemotePath, PathBuf, usize)> = VecDeque::new();
        for f in files {
            queue.push_back((f.clone(), to.join(local_name(&file_name(f))?), 0));
        }
        while let Some((remote, local, depth)) = queue.pop_front() {
            check(t)?;
            let link = self.sftp.symlink_metadata(remote.clone()).await?.is_symlink();
            let meta = match self.sftp.metadata(remote.clone()).await {
                Ok(meta) => meta,
                Err(_) if link => continue, // a link to nowhere
                Err(e) => return Err(e.into()),
            };
            if meta.is_dir() {
                // Links to folders inside a folder could loop forever, so only real ones count.
                if (link && depth > 0) || depth > MAX_DEPTH {
                    continue;
                }
                for e in self.entries(&remote).await? {
                    let (from, to) = (join(&remote, e.raw.as_bytes()), local.join(local_name(&e.raw)?));
                    queue.push_back((from, to, depth + 1));
                }
                folders.push(local);
            } else if meta.is_regular() {
                t.total.fetch_add(meta.size.unwrap_or(0), Ordering::Relaxed);
                plan.push((remote, local, meta));
            }
        }
        for folder in folders {
            tokio::fs::create_dir_all(folder).await?;
        }
        let mut all = replace.then_some(true);
        for (remote, local, meta) in plan {
            check(t)?;
            let name = local.file_name().unwrap_or_default().to_string_lossy().into_owned();
            let exists = tokio::fs::symlink_metadata(&local).await.is_ok();
            if exists && !self.may_write(&name, &mut all).await? {
                t.total.fetch_sub(meta.size.unwrap_or(0), Ordering::Relaxed);
                continue;
            }
            // Arrives under a temporary name: a cut connection never leaves a half file that
            // looks whole. The name is one nobody uses, so no file of the person's is touched.
            let (partial, file) = new_partial(&local).await.with_context(|| trf!("ao baixar {name}", "while downloading {name}"))?;
            if let Err(e) = self.receive_file(&remote, file, t).await {
                tokio::fs::remove_file(&partial).await.ok();
                return Err(e.context(trf!("ao baixar {name}", "while downloading {name}")));
            }
            if let Some(mtime) = meta.mtime.filter(|_| keep_dates) {
                let when = UNIX_EPOCH + Duration::from_secs(mtime as u64);
                let file = std::fs::OpenOptions::new().write(true).open(&partial);
                file.and_then(|f| f.set_modified(when)).ok();
            }
            tokio::fs::rename(&partial, &local)
                .await
                .with_context(|| trf!("ao gravar {name}", "while saving {name}"))?;
        }
        Ok(())
    }

    async fn receive_file(&self, remote: &RemotePath, mut to: tokio::fs::File, t: &Transfer) -> Result<()> {
        let mut from = self.sftp.open(remote.clone()).await?;
        let mut buffer = vec![0; COPY_BUFFER];
        loop {
            check(t)?;
            let n = from.read(&mut buffer).await?;
            if n == 0 {
                break;
            }
            to.write_all(&buffer[..n]).await?;
            self.advance(t, n);
        }
        to.flush().await?;
        to.sync_all().await?;
        from.close().await.ok();
        Ok(())
    }

    async fn upload(&self, files: &[PathBuf], to: &RemotePath, keep_dates: bool, t: &Transfer) -> Result<()> {
        let mut plan = Vec::new();
        let mut folders = Vec::new();
        let mut queue: VecDeque<(PathBuf, RemotePath, usize)> = VecDeque::new();
        for f in files {
            let name = f.file_name().ok_or_else(|| anyhow!(trf!("{} não pode ser enviado", "{} cannot be uploaded", f.display())))?;
            queue.push_back((f.clone(), join(to, name.to_string_lossy().as_bytes()), 0));
        }
        while let Some((local, remote, depth)) = queue.pop_front() {
            check(t)?;
            let link = tokio::fs::symlink_metadata(&local).await?.is_symlink();
            let meta = match tokio::fs::metadata(&local).await {
                Ok(meta) => meta,
                Err(_) if link => continue,
                Err(e) => return Err(e.into()),
            };
            if meta.is_dir() {
                if (link && depth > 0) || depth > MAX_DEPTH {
                    continue;
                }
                let mut dir = tokio::fs::read_dir(&local).await?;
                while let Some(e) = dir.next_entry().await? {
                    let name = e.file_name();
                    queue.push_back((e.path(), join(&remote, name.to_string_lossy().as_bytes()), depth + 1));
                }
                folders.push(remote);
            } else if meta.is_file() {
                t.total.fetch_add(meta.len(), Ordering::Relaxed);
                plan.push((local, remote, meta.len()));
            }
        }
        for folder in folders {
            if self.sftp.metadata(folder.clone()).await.is_err() {
                self.sftp
                    .create_dir(folder.clone())
                    .await
                    .with_context(|| trf!("ao criar a pasta {}", "while creating the folder {}", file_name(&folder)))?;
            }
        }
        let mut all = None;
        for (local, remote, size) in plan {
            check(t)?;
            let exists = self.sftp.symlink_metadata(remote.clone()).await.is_ok();
            if exists && !self.may_write(&file_name(&remote).to_string(), &mut all).await? {
                t.total.fetch_sub(size, Ordering::Relaxed);
                continue;
            }
            // Writing empties the file first: over itself, it would be lost. A copy goes instead.
            let copy = std::env::temp_dir().join(format!("mao-sshclient-{:032x}", rand::random::<u128>()));
            let staged = self.here && exists;
            let sent = async {
                if staged {
                    tokio::fs::copy(&local, &copy).await?;
                    if keep_dates {
                        let when = tokio::fs::metadata(&local).await?.modified()?;
                        std::fs::OpenOptions::new().write(true).open(&copy).and_then(|f| f.set_modified(when)).ok();
                    }
                }
                self.send_file(if staged { &copy } else { &local }, &remote, keep_dates, t).await
            }
            .await;
            if staged {
                tokio::fs::remove_file(&copy).await.ok();
            }
            if let Err(e) = sent {
                if !exists {
                    self.sftp.remove_file(remote.clone()).await.ok();
                }
                return Err(e.context(trf!("ao enviar {}", "while uploading {}", file_name(&remote))));
            }
        }
        Ok(())
    }

    async fn send_file(&self, local: &Path, remote: &RemotePath, keep_dates: bool, t: &Transfer) -> Result<()> {
        let mut from = tokio::fs::File::open(local).await?;
        let modified = from.metadata().await?.modified().ok();
        let mut to = self.sftp.create(remote.clone()).await?;
        let mut buffer = vec![0; COPY_BUFFER];
        let copied: Result<()> = async {
            loop {
                check(t)?;
                let n = from.read(&mut buffer).await?;
                if n == 0 {
                    return Ok(());
                }
                to.write_all(&buffer[..n]).await?;
                self.advance(t, n);
            }
        }
        .await;
        // Closing waits for the server to confirm every block.
        let closed = to.close().await;
        copied?;
        closed?;
        if let Some(secs) = modified.filter(|_| keep_dates).and_then(seconds) {
            let mut times = FileAttributes::empty();
            times.atime = Some(secs);
            times.mtime = Some(secs);
            self.sftp.set_metadata(remote.clone(), times).await.ok();
        }
        Ok(())
    }

    fn advance(&self, t: &Transfer, n: usize) {
        t.done.fetch_add(n as u64, Ordering::Relaxed);
        (self.emit)(SftpEvent::Progress);
    }
}

fn check(t: &Transfer) -> Result<()> {
    if t.cancel.load(Ordering::Relaxed) {
        bail!(tr!("cancelada", "cancelled"));
    }
    Ok(())
}

fn seconds(t: SystemTime) -> Option<u32> {
    t.duration_since(UNIX_EPOCH).ok()?.as_secs().try_into().ok()
}

fn label(names: impl Iterator<Item = String>) -> String {
    let names: Vec<String> = names.collect();
    match names.as_slice() {
        [] => String::new(),
        [one] => one.clone(),
        [first, rest @ ..] => trf!("{first} e mais {}", "{first} and {} more", rest.len()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths() {
        assert_eq!(parent(&"/home/ana".into()).to_string(), "/home");
        assert_eq!(parent(&"/home/".into()).to_string(), "/");
        assert_eq!(parent(&"/".into()).to_string(), "/");
        assert_eq!(file_name(&"/home/ana/x.txt".into()).to_string(), "x.txt");
        assert_eq!(file_name(&"/home/ana/".into()).to_string(), "ana");
        assert_eq!(join(&"/".into(), b"x").to_string(), "/x");
        assert_eq!(join(&"/a".into(), b"x").to_string(), "/a/x");
    }

    #[test]
    fn labels_follow_the_language() {
        use crate::i18n::{with_lang, Lang};
        let names = || ["a", "b", "c"].map(String::from).into_iter();
        with_lang(Lang::En, || assert_eq!(label(names()), "a and 2 more"));
        with_lang(Lang::Pt, || assert_eq!(label(names()), "a e mais 2"));
    }

    #[test]
    fn a_server_cannot_choose_where_a_download_lands() {
        for bad in ["..", ".", "", "../x", "a/b", "/etc/passwd"] {
            assert!(local_name(&bad.into()).is_err(), "{bad}");
        }
        assert_eq!(local_name(&"relatório.pdf".into()).unwrap(), "relatório.pdf");
        if cfg!(windows) {
            assert_eq!(local_name(&"..\\..\\x".into()).unwrap(), ".._.._x");
            assert_eq!(local_name(&"C:evil".into()).unwrap(), "C_evil");
            assert_eq!(local_name(&"NUL.txt".into()).unwrap(), "_NUL.txt");
            assert_eq!(local_name(&"fim. ".into()).unwrap(), "fim");
        }
    }
}
