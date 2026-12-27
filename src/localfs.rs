//! The files of this computer, or of a Linux in its WSL, served to the file browser the way a server
//! does: the browser in `sftp.rs` is one and the same for every kind of session.

use std::collections::HashMap;
use std::fs::Metadata;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::PathBuf;

use anyhow::{Context as _, Result};
use russh_sftp::protocol::{
    Attrs, Data, File, FileAttributes, Handle, Name, OpenFlags, SftpHandle, SftpString, Status, StatusCode,
};
use russh_sftp::server::{self, StatusReply};
use tokio::sync::oneshot;

use crate::sidebar::quote;

/// Runs a small script in the Linux the files belong to and gives back what it wrote.
type Linux = Box<dyn Fn(&str) -> Option<String> + Send>;

/// Where the files are.
pub struct Place {
    /// The folder "opened" by default.
    pub home: SftpString,
    /// How this system reaches the "/" of the WSL's Linux, and who answers for what Windows can't do
    /// there. None: the files are this very system's.
    pub linux: Option<(PathBuf, Linux)>,
}

/// Starts answering a file browser; the other end goes to `sftp::open`.
pub fn start(place: Place) -> Result<tokio::io::DuplexStream> {
    let (ours, theirs) = tokio::io::duplex(1024 * 1024);
    let (end, ended) = oneshot::channel::<()>();
    let files = Files { place, open: HashMap::new(), next: 0, _end: end };
    // Reading a disk blocks: away from the threads the connections use.
    std::thread::Builder::new().name("local-files".into()).spawn(move || {
        let Ok(runtime) = tokio::runtime::Builder::new_current_thread().build() else { return };
        runtime.block_on(async {
            server::run(ours, files).await;
            ended.await.ok();
        });
    })?;
    Ok(theirs)
}

struct Files {
    place: Place,
    open: HashMap<Vec<u8>, Open>,
    next: u64,
    /// Let go of with the rest, when the browser is gone.
    _end: oneshot::Sender<()>,
}

enum Open {
    File(std::fs::File),
    Folder(Vec<File>),
}

impl Place {
    /// From the browser's path to this system's.
    fn path(&self, path: &SftpString) -> PathBuf {
        match &self.linux {
            None => from_bytes(path.as_bytes()),
            Some((root, _)) => {
                let text = tidy(&String::from_utf8_lossy(path.as_bytes()));
                let (mut at, rest) = match drive(&text).filter(|(d, _)| cfg!(windows) && d.is_dir()) {
                    Some((drive, rest)) => (drive, rest),
                    None => (root.clone(), text.as_str()),
                };
                at.extend(rest.split('/').filter(|p| !p.is_empty()).map(to_windows));
                at
            }
        }
    }

    fn ask(&self, script: &str) -> Option<String> {
        self.linux.as_ref().and_then(|(_, ask)| ask(script))
    }

    /// Where a path leads once every link on the way is followed.
    fn real(&self, path: &SftpString) -> io::Result<SftpString> {
        // From the home, unless it says otherwise. Put together by hand: Windows would use its own bar.
        let mut full = self.home.as_bytes().to_vec();
        match path.as_bytes() {
            b"" | b"." | b"~" => {}
            p if p.starts_with(b"/") => full = p.to_vec(),
            p => {
                full.push(b'/');
                full.extend_from_slice(p.strip_prefix(b"~/").unwrap_or(p));
            }
        }
        if self.linux.is_none() {
            return Ok(to_bytes(&std::fs::canonicalize(from_bytes(&full))?));
        }
        let text = String::from_utf8_lossy(&full);
        let tidied = SftpString::from(tidy(&text));
        // Only a path with a link on the way needs the Linux.
        let mut at = String::new();
        let plain = tidy(&text).split('/').filter(|p| !p.is_empty()).all(|part| {
            at = format!("{at}/{part}");
            std::fs::symlink_metadata(self.path(&at.as_str().into())).is_ok_and(|m| !m.is_symlink())
        });
        if plain {
            return Ok(tidied);
        }
        self.followed(&tidied).ok_or_else(|| io::ErrorKind::NotFound.into())
    }

    fn followed(&self, path: &SftpString) -> Option<SftpString> {
        let text = String::from_utf8_lossy(path.as_bytes()).into_owned();
        let real = self.ask(&format!("readlink -e -- {}", quote(&text)))?;
        let real = real.strip_suffix('\n').unwrap_or(&real);
        real.starts_with('/').then(|| real.into())
    }

    /// This system's path to what a link leads to, or to the file itself.
    fn target(&self, path: &SftpString) -> PathBuf {
        let here = self.path(path);
        if self.linux.is_some() && std::fs::symlink_metadata(&here).map_or(true, |m| m.is_symlink()) {
            if let Some(real) = self.followed(path) {
                return self.path(&real);
            }
        }
        here
    }

    fn remove_link(&self, path: &SftpString) -> io::Result<()> {
        let here = self.path(path);
        let removed = std::fs::remove_file(&here);
        if removed.is_ok() || self.linux.is_none() {
            return removed;
        }
        self.ask(&format!("rm -f -- {}", quote(&String::from_utf8_lossy(path.as_bytes()))));
        if std::fs::symlink_metadata(&here).is_ok() { removed } else { Ok(()) }
    }

    fn attributes(&self, meta: &Metadata) -> FileAttributes {
        let mut a = FileAttributes::from(meta);
        if self.linux.is_some() {
            // Windows doesn't know who may do what in there: better nothing than a guess.
            (a.uid, a.gid) = (None, None);
            a.permissions = a.permissions.map(|p| p & !0o7777);
        }
        a
    }
}

/// "/mnt/c/Users" is the Windows disk itself, which can't be reached through the Linux.
fn drive(path: &str) -> Option<(PathBuf, &str)> {
    let rest = path.strip_prefix("/mnt/")?;
    let (letter, rest) = rest.split_once('/').unwrap_or((rest, ""));
    let mut chars = letter.chars();
    let c = chars.next().filter(|c| c.is_ascii_lowercase() && chars.next().is_none())?;
    Some((PathBuf::from(format!(r"\\?\{}:\", c.to_ascii_uppercase())), rest))
}

/// An absolute path with no ".", ".." or double bars.
fn tidy(path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => drop(parts.pop()),
            p => parts.push(p),
        }
    }
    format!("/{}", parts.join("/"))
}

/// Characters Windows doesn't take in names; the WSL shows them moved up to U+F000.
const REFUSED: &str = "<>:\"\\|?*";

fn to_windows(name: &str) -> String {
    let moved = |c: char| if c.is_ascii_control() || REFUSED.contains(c) { char::from_u32(0xf000 + c as u32).unwrap_or(c) } else { c };
    if cfg!(windows) { name.chars().map(moved).collect() } else { name.to_owned() }
}

#[cfg_attr(unix, allow(dead_code))]
fn from_windows(name: &str) -> String {
    let back = |c: char| {
        let low = (c as u32).checked_sub(0xf000).and_then(char::from_u32);
        low.filter(|l| *l != '\0' && (l.is_ascii_control() || REFUSED.contains(*l))).unwrap_or(c)
    };
    name.chars().map(back).collect()
}

/// Names on Linux and Mac may not be valid text, and are kept as they are.
fn from_bytes(bytes: &[u8]) -> PathBuf {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        std::ffi::OsStr::from_bytes(bytes).into()
    }
    #[cfg(not(unix))]
    String::from_utf8_lossy(bytes).into_owned().into()
}

pub fn to_bytes(path: &(impl AsRef<std::ffi::OsStr> + ?Sized)) -> SftpString {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        SftpString::from(path.as_ref().as_bytes())
    }
    #[cfg(not(unix))]
    SftpString::from(from_windows(&path.as_ref().to_string_lossy()))
}

fn failure(e: io::Error) -> StatusReply {
    match e.kind() {
        io::ErrorKind::NotFound => StatusCode::NoSuchFile.with_message(tr!("não encontrado", "not found")),
        io::ErrorKind::PermissionDenied => StatusCode::PermissionDenied.with_message(tr!("sem permissão", "not allowed")),
        _ => StatusCode::Failure.with_message(e.to_string()),
    }
}

fn ok(id: u32) -> Status {
    Status { id, status_code: StatusCode::Ok, error_message: "Ok".into(), language_tag: "en".into() }
}

impl Files {
    fn keep(&mut self, id: u32, open: Open) -> Handle {
        self.next += 1;
        let name = self.next.to_string();
        self.open.insert(name.clone().into_bytes(), open);
        Handle { id, handle: name.into() }
    }

    fn file(&mut self, handle: &SftpHandle) -> Result<&mut std::fs::File, StatusReply> {
        match self.open.get_mut(handle.as_bytes()) {
            Some(Open::File(f)) => Ok(f),
            _ => Err(StatusCode::Failure.into()),
        }
    }
}

impl server::Handler for Files {
    type Error = StatusReply;

    fn unimplemented(&self) -> StatusReply {
        StatusCode::OpUnsupported.into()
    }

    async fn open(&mut self, id: u32, name: SftpString, flags: OpenFlags, _: FileAttributes) -> Result<Handle, StatusReply> {
        let file = std::fs::OpenOptions::from(flags).open(self.place.target(&name)).map_err(failure)?;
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
            return Err(StatusCode::Eof.into());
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
        let meta = std::fs::symlink_metadata(self.place.path(&path)).map_err(failure)?;
        Ok(Attrs { id, attrs: self.place.attributes(&meta) })
    }

    async fn stat(&mut self, id: u32, path: SftpString) -> Result<Attrs, StatusReply> {
        let meta = std::fs::metadata(self.place.target(&path)).map_err(failure)?;
        Ok(Attrs { id, attrs: self.place.attributes(&meta) })
    }

    async fn fstat(&mut self, id: u32, handle: SftpHandle) -> Result<Attrs, StatusReply> {
        let meta = self.file(&handle)?.metadata().map_err(failure)?;
        Ok(Attrs { id, attrs: self.place.attributes(&meta) })
    }

    /// Only the date: the browser changes nothing else.
    async fn setstat(&mut self, id: u32, path: SftpString, attrs: FileAttributes) -> Result<Status, StatusReply> {
        if attrs.mtime.is_some() {
            let when = attrs.modified().map_err(failure)?;
            let file = std::fs::OpenOptions::new().write(true).open(self.place.target(&path)).map_err(failure)?;
            file.set_modified(when).map_err(failure)?;
        }
        Ok(ok(id))
    }

    async fn opendir(&mut self, id: u32, path: SftpString) -> Result<Handle, StatusReply> {
        let mut files = Vec::new();
        for e in std::fs::read_dir(self.place.target(&path)).map_err(failure)? {
            let e = e.map_err(failure)?;
            // One that vanished or can't be looked at doesn't hide the others.
            let attrs = e.metadata().map(|m| self.place.attributes(&m)).unwrap_or_default();
            files.push(File::new(to_bytes(&e.file_name()), attrs));
        }
        Ok(self.keep(id, Open::Folder(files)))
    }

    async fn readdir(&mut self, id: u32, handle: SftpHandle) -> Result<Name, StatusReply> {
        match self.open.get_mut(handle.as_bytes()) {
            // In pieces: a folder may hold more names than one answer can carry.
            Some(Open::Folder(files)) if !files.is_empty() => {
                Ok(Name { id, files: files.drain(..files.len().min(200)).collect() })
            }
            Some(Open::Folder(_)) => Err(StatusCode::Eof.into()),
            _ => Err(StatusCode::Failure.into()),
        }
    }

    async fn remove(&mut self, id: u32, path: SftpString) -> Result<Status, StatusReply> {
        self.place.remove_link(&path).map_err(failure).map(|()| ok(id))
    }

    async fn mkdir(&mut self, id: u32, path: SftpString, _: FileAttributes) -> Result<Status, StatusReply> {
        std::fs::create_dir(self.place.path(&path)).map_err(failure).map(|()| ok(id))
    }

    async fn rmdir(&mut self, id: u32, path: SftpString) -> Result<Status, StatusReply> {
        std::fs::remove_dir(self.place.path(&path)).map_err(failure).map(|()| ok(id))
    }

    async fn realpath(&mut self, id: u32, path: SftpString) -> Result<Name, StatusReply> {
        let real = self.place.real(&path).map_err(failure)?;
        Ok(Name { id, files: vec![File::dummy(real)] })
    }

    async fn rename(&mut self, id: u32, from: SftpString, to: SftpString) -> Result<Status, StatusReply> {
        std::fs::rename(self.place.path(&from), self.place.path(&to)).map_err(failure).map(|()| ok(id))
    }
}

/// The files of a Linux of the WSL, which `ask` runs scripts in.
pub fn wsl(ask: impl Fn(&str) -> Option<String> + Send + 'static) -> Result<Place> {
    let answer = ask("echo \"$WSL_DISTRO_NAME\"\npwd\n")
        .context(tr!("o WSL não respondeu", "the WSL did not answer"))?;
    let mut lines = answer.lines();
    let (name, home) = (lines.next().unwrap_or_default(), lines.next().unwrap_or("/"));
    // This form takes any name as it is, even the ones Windows reserves.
    let roots = ["wsl.localhost", "wsl$"].map(|host| PathBuf::from(format!(r"\\?\UNC\{host}\{name}\")));
    let root = roots.into_iter().find(|r| r.is_dir()).context(tr!(
        "o Windows não conseguiu abrir os arquivos do WSL",
        "Windows could not open the files of the WSL"
    ))?;
    Ok(Place { home: home.into(), linux: Some((root, Box::new(ask))) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_disks_are_opened_directly() {
        assert_eq!(drive("/mnt/c/Users/ana"), Some((r"\\?\C:\".into(), "Users/ana")));
        assert_eq!(drive("/mnt/d"), Some((r"\\?\D:\".into(), "")));
        for other in ["/mnt", "/mnt/dados/x", "/mnt/C", "/home/c", "/mntc/x"] {
            assert_eq!(drive(other), None, "{other}");
        }
    }

    #[test]
    fn paths_never_climb_above_the_root() {
        assert_eq!(tidy("/a/../../b//./c/"), "/b/c");
        assert_eq!(tidy("/.."), "/");
    }

    #[test]
    fn names_windows_refuses_go_and_come_back() {
        assert_eq!(from_windows("a\u{f03a}b\u{f03f}.txt"), "a:b?.txt");
        assert_eq!(from_windows("ação \u{f0ff}\u{e000}"), "ação \u{f0ff}\u{e000}");
        if cfg!(windows) {
            assert_eq!(to_windows("a:b?.txt"), "a\u{f03a}b\u{f03f}.txt");
        }
    }
}
