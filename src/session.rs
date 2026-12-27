//! What the screen knows about one open connection.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use eframe::egui;
use tokio::sync::mpsc;

use crate::company;
use crate::sftp::{Entry, RemotePath, SftpCommand, SftpEvent, Transfer};
use crate::local;
use crate::ssh::{self, Command, Event, Target};
use crate::term::{Input, Terminal};
use crate::vault::{Bookmark, Kind};

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Connecting(String),
    Connected,
    /// Ended, with the reason when it wasn't a normal exit.
    Ended(Option<String>),
}

#[derive(Clone, Copy, PartialEq)]
pub enum SortBy {
    Name,
    Size,
    Modified,
}

/// The file browser of one connection.
pub struct Files {
    pub path: Option<RemotePath>,
    pub path_text: String,
    pub entries: Vec<Entry>,
    /// Selected names (raw), so a refresh keeps the selection.
    pub selected: BTreeSet<Vec<u8>>,
    pub anchor: Option<usize>,
    pub unavailable: Option<String>,
    pub transfers: Vec<Arc<Transfer>>,
    pub sort: (SortBy, bool),
}

impl Default for Files {
    fn default() -> Self {
        Self {
            path: None,
            path_text: String::new(),
            entries: Vec::new(),
            selected: BTreeSet::new(),
            anchor: None,
            unavailable: None,
            transfers: Vec::new(),
            sort: (SortBy::Name, true),
        }
    }
}

impl Files {
    pub fn show(&mut self, path: RemotePath, entries: Vec<Entry>) {
        if self.path.as_ref().map(|p| p.as_bytes()) != Some(path.as_bytes()) {
            self.selected.clear();
            self.anchor = None;
        }
        self.path_text = path.to_string();
        self.path = Some(path);
        self.entries = entries;
        let names: BTreeSet<Vec<u8>> = self.entries.iter().map(|e| e.raw.as_bytes().to_vec()).collect();
        self.selected.retain(|n| names.contains(n));
        self.sort();
    }

    /// Folders always come first, as in the original.
    pub fn sort(&mut self) {
        let (by, up) = self.sort;
        self.entries.sort_by(|a, b| {
            let order = match by {
                SortBy::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
                SortBy::Size => a.size.cmp(&b.size),
                SortBy::Modified => a.modified.cmp(&b.modified),
            };
            b.is_dir.cmp(&a.is_dir).then(if up { order } else { order.reverse() })
        });
    }

    pub fn full_path(&self, name: &[u8]) -> Option<RemotePath> {
        Some(crate::sftp::join(self.path.as_ref()?, name))
    }

    pub fn selected_paths(&self) -> Vec<RemotePath> {
        self.selected.iter().filter_map(|n| self.full_path(n)).collect()
    }
}

/// What reaches the screen from connections and file dialogs. The first number is the tab, the
/// second its attempt: a reconnected tab ignores what its old connection still says.
pub enum Message {
    Session(u64, u64, Event),
    UploadPicked(u64, Vec<PathBuf>),
    DownloadPicked(u64, Vec<RemotePath>, PathBuf),
    KeyPicked { name: String, text: String },
    SaveOutput(u64, PathBuf),
    /// The name and text of each terminal, and the folder for their files.
    SaveOutputs(Vec<(String, String)>, PathBuf),
    /// From the company's Vault; the number tells an old answer from a current one.
    Company(u64, CompanyNews),
    Update(crate::update::State),
    CaPicked(String),
    VaultPicked(PathBuf),
    VaultExport(PathBuf),
    RecordFolder(PathBuf),
    Error(String),
}

pub enum CompanyNews {
    Entered(company::Session),
    Servers(company::Servers),
    Failed(String),
}

pub type Inbox = std::sync::mpsc::Sender<Message>;

pub struct Tab {
    pub id: u64,
    pub attempt: u64,
    pub bookmark: Bookmark,
    /// Given to this tab only; the saved session keeps its own.
    pub name: Option<String>,
    /// Chosen for this tab, while it's open.
    pub color: Option<egui::Color32>,
    pub terminal: Arc<Mutex<Terminal>>,
    commands: mpsc::UnboundedSender<Command>,
    pub state: State,
    pub files: Files,
    /// Has a place on the MultiCast screen.
    pub in_multi: bool,
    /// Ticked there: gets what is typed. See `casts`.
    pub multi: bool,
    /// The person already saw this tab's latest state.
    pub seen: bool,
    /// The key exchange agreed with the server, once known.
    pub kex: Option<String>,
}

impl Tab {
    pub fn open(
        id: u64,
        target: Target,
        scrollback: usize,
        runtime: &tokio::runtime::Runtime,
        inbox: &Inbox,
        ctx: &egui::Context,
    ) -> Self {
        let mut tab = Self {
            id,
            attempt: 0,
            bookmark: target.bookmark.clone(),
            name: None,
            color: None,
            terminal: Arc::new(Mutex::new(Terminal::new(80, 24, scrollback))),
            commands: mpsc::unbounded_channel().0,
            state: State::Ended(None),
            files: Files::default(),
            in_multi: true,
            multi: true,
            seen: true,
            kex: None,
        };
        tab.connect(target, runtime, inbox, ctx);
        tab
    }

    /// Gets what is typed in MultiCast. One taken off its screen never does, ticked or not.
    pub fn casts(&self) -> bool {
        self.in_multi && self.multi
    }

    /// Starts (or restarts) the connection, keeping what is already on the screen.
    pub fn connect(
        &mut self,
        target: Target,
        runtime: &tokio::runtime::Runtime,
        inbox: &Inbox,
        ctx: &egui::Context,
    ) {
        let (commands, receiver) = mpsc::unbounded_channel();
        self.attempt += 1;
        self.kex = None;
        self.commands = commands.clone();
        self.bookmark = target.bookmark.clone();
        self.state = State::Connecting(match target.bookmark.kind {
            Kind::Ssh => trf!("Conectando a {}…", "Connecting to {}…", target.bookmark.host),
            _ => tr!("Abrindo o terminal…", "Opening the terminal…").into(),
        });
        self.files = Files { transfers: std::mem::take(&mut self.files.transfers), ..Files::default() };
        let outbox = self.terminal.lock().unwrap().outbox.clone();
        outbox.lock().unwrap().reply =
            Some(Box::new(move |bytes| drop(commands.send(Command::Input(bytes)))));

        let (id, attempt) = (self.id, self.attempt);
        let (inbox, ctx) = (inbox.clone(), ctx.clone());
        let emit: ssh::Emit = Arc::new(move |event| {
            // These two only mean "draw again"; queueing them would pile up under heavy output.
            if !matches!(event, Event::Output | Event::Sftp(SftpEvent::Progress)) {
                inbox.send(Message::Session(id, attempt, event)).ok();
            }
            ctx.request_repaint();
        });
        let terminal = self.terminal.clone();
        match target.bookmark.kind {
            Kind::Ssh => runtime.spawn(ssh::run(target, terminal, receiver, emit)),
            _ => runtime.spawn(local::run(target, terminal, receiver, emit)),
        };
    }

    pub fn title(&self) -> String {
        self.name.clone().unwrap_or_else(|| self.bookmark.title())
    }

    /// The name the person chose; empty when the address is shown instead.
    pub fn given_name(&self) -> String {
        self.name.clone().unwrap_or_else(|| self.bookmark.name.clone())
    }

    pub fn connected(&self) -> bool {
        self.state == State::Connected
    }

    pub fn send(&self, command: Command) {
        self.commands.send(command).ok();
    }

    pub fn sftp(&self, command: SftpCommand) {
        self.send(Command::Sftp(command));
    }

    pub fn refresh_files(&self) {
        if let Some(path) = &self.files.path {
            self.sftp(SftpCommand::List(path.clone()));
        }
    }

    /// Sends keys, text or a paste, encoded the way this terminal's program expects.
    pub fn input(&self, input: &Input) {
        if !self.connected() {
            return;
        }
        let mut t = self.terminal.lock().unwrap();
        let bytes = t.encode(input);
        if !bytes.is_empty() {
            t.scroll_to_bottom();
            t.clear_selection();
            drop(t);
            self.send(Command::Input(bytes));
        }
    }
}

impl Drop for Tab {
    fn drop(&mut self) {
        self.send(Command::Close);
        for t in &self.files.transfers {
            t.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }
}

/// Splits "user@host:port" as typed in the quick-connect box. IPv6 goes in brackets.
pub fn parse_address(text: &str) -> Option<Bookmark> {
    let text = text.trim();
    let text = text.strip_prefix("ssh://").or(text.strip_prefix("ssh ")).unwrap_or(text).trim();
    let (user, rest) = text.rsplit_once('@').unwrap_or(("", text));
    let (host, port) = if let Some(rest) = rest.strip_prefix('[') {
        let (host, after) = rest.split_once(']')?;
        (host, after.strip_prefix(':'))
    } else {
        match rest.split_once(':') {
            // More than one colon: a bare IPv6 address.
            Some((_, p)) if p.contains(':') => (rest, None),
            Some((h, p)) => (h, Some(p)),
            None => (rest, None),
        }
    };
    let port = match port {
        Some(p) => p.parse::<u16>().ok().filter(|p| *p > 0)?,
        None => 22,
    };
    if host.is_empty() || host.contains(char::is_whitespace) {
        return None;
    }
    Some(Bookmark {
        host: host.into(),
        port,
        user: user.into(),
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quick_connect_addresses() {
        let parse = |s: &str| parse_address(s).map(|b| (b.user, b.host, b.port));
        let is = |u: &str, h: &str, p| Some((u.to_owned(), h.to_owned(), p));
        assert_eq!(parse("ana@exemplo.com:2222"), is("ana", "exemplo.com", 2222));
        assert_eq!(parse(" ssh ana@10.0.0.1 "), is("ana", "10.0.0.1", 22));
        assert_eq!(parse("exemplo.com"), is("", "exemplo.com", 22));
        assert_eq!(parse("ana@[::1]:22"), is("ana", "::1", 22));
        assert_eq!(parse("fe80::1"), is("", "fe80::1", 22));
        for bad in ["", "ana@", "h:0", "h:99999", "h:abc", "dois nomes"] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }
}
