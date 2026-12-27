//! The main window: toolbar, tabs, split panes, MultiCast and the keyboard.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use eframe::egui::{self, Color32, Event as UiEvent, EventFilter, Id, Key, Modifiers, Rect, RichText, Ui};
use egui_phosphor::regular as icon;

use crate::company::{self, Method};
use crate::dialogs::{CompanyForm, Dialog, Editor, Import, NameKind};
use crate::session::{parse_address, CompanyNews, Inbox, Message, State, Tab};
use crate::sftp::{RemotePath, SftpCommand, SftpEvent};
use crate::ssh::{Command, Event, Target};
use crate::term::{self, Input, ViewOptions};
use crate::theme::{self, ribbon_button, weak, ACCENT, BLUE, GREEN, PURPLE, RED, YELLOW};
use crate::record::{self, Plan};
use crate::update;
use crate::vault::{self, AuthKind, Bookmark, Kind, Settings, Vault, VaultError};

/// The original's splitter thickness.
const SPLITTER: f32 = 4.0;
/// MultiCast: the space between terminals and the line around each one.
const GRID_GAP: f32 = 8.0;
const GRID_LINE: f32 = 2.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Layout {
    Single,
    /// Two terminals side by side.
    Columns,
    /// Two terminals one above the other.
    Rows,
    Four,
}

impl Layout {
    pub fn panes(self) -> usize {
        match self {
            Self::Single => 1,
            Self::Columns | Self::Rows => 2,
            Self::Four => 4,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Side {
    Sessions,
    Files,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    NewSession,
    Edit(u64),
    Copy(u64),
    Remove(u64),
    Open(u64),
    /// Every session of a folder; true for the company's servers.
    OpenFolder(String, bool),
    /// Sign in to the company's Vault.
    Company,
    CompanyRefresh,
    CompanyLeave,
    QuickConnect,
    FocusQuick,
    Select(u64),
    Step(i32),
    Close(u64),
    CloseActive,
    CloseOthers(u64),
    Reconnect(u64),
    DuplicateActive,
    Duplicate(u64),
    SaveTab(u64),
    RenameTab(u64),
    ColorTab(u64, Option<Color32>),
    /// To this place in the row of tabs.
    MoveTab(u64, usize),
    RenameSaved(u64),
    RenameActive,
    Layout(Layout),
    Multi,
    MultiAll(bool),
    MultiInvert,
    /// Puts a session on the MultiCast screen, or takes it off; the connection goes on.
    MultiMember(u64, bool),
    Side(Side),
    Sidebar,
    Fullscreen,
    SaveOutput,
    /// The output of each of these, asked for once.
    SaveOutputs(Vec<u64>),
    CopyText,
    Paste,
    Find,
    Zoom(f32),
    Settings,
    Help,
    Lock,
    Theme,
    CheckUpdate,
    /// Opens the page with the newer version.
    GetUpdate,
}

struct Edit {
    tab: u64,
    remote: RemotePath,
    local: PathBuf,
    modified: Option<SystemTime>,
}

#[derive(Default)]
struct Find {
    text: String,
    fresh: bool,
    missing: bool,
}

struct Shot {
    path: PathBuf,
    frame: u32,
    done: Arc<std::sync::atomic::AtomicBool>,
}

/// The person's sign-in to the company's Vault and the servers it gave.
#[derive(Default)]
pub struct Company {
    pub session: Option<company::Session>,
    pub servers: Vec<Bookmark>,
    pub broken: usize,
    pub busy: bool,
    pub error: String,
    /// Answers to an older request are ignored.
    round: u64,
    /// Waiting for the browser, which can be given up.
    browser: Option<tokio::task::AbortHandle>,
}

/// Development only: drives the program frame by frame to check it for real.
#[cfg(feature = "devtools")]
pub type Script = Box<dyn FnMut(&mut App, &egui::Context, &mut egui::RawInput, u32)>;

pub struct App {
    pub runtime: tokio::runtime::Runtime,
    pub(crate) inbox: Inbox,
    messages: Receiver<Message>,
    vault_path: PathBuf,
    pub vault: Option<Vault>,
    pub company: Company,
    pub update: update::State,
    /// Where the versions are published.
    pub releases: String,
    pub settings: Settings,
    gate: Gate,
    pub tabs: Vec<Tab>,
    next_tab: u64,
    pub layout: Layout,
    pub panes: [Option<u64>; 4],
    pub active: usize,
    split: egui::Vec2,
    pub multi: bool,
    /// MultiCast is on, behind a session that was taken off its screen.
    multi_behind: bool,
    sync_scroll: bool,
    pub side: Option<Side>,
    pub(crate) filter: String,
    quick: String,
    focus_quick: bool,
    pub dialogs: VecDeque<Dialog>,
    pub(crate) dialog_fresh: bool,
    pub actions: Vec<Action>,
    toast: Option<(String, Instant)>,
    edits: Vec<Edit>,
    edit_dir: Option<PathBuf>,
    edits_checked: Instant,
    find: Option<Find>,
    focus_terminal: bool,
    /// A terminal has the keyboard, in this frame and in the one before.
    terminal_focused: bool,
    was_focused: bool,
    save_at: Option<Instant>,
    /// The folder the open sessions were told to record in.
    recording: Option<PathBuf>,
    last_input: Instant,
    clipboard: Option<arboard::Clipboard>,
    leaving: bool,
    shot: Option<Shot>,
    #[cfg(feature = "devtools")]
    pub script: Option<Script>,
    #[cfg(feature = "devtools")]
    pub script_frame: u32,
}

#[derive(Default)]
struct Gate {
    password: String,
    again: String,
    error: String,
    /// A vault from elsewhere, to start with instead of an empty one.
    import: Option<PathBuf>,
}

fn terminal_id(tab: u64) -> Id {
    Id::unique(("terminal", tab))
}

impl App {
    pub fn new(ctx: &egui::Context, vault_path: PathBuf, screenshot: Option<PathBuf>) -> Self {
        theme::fonts(ctx);
        let settings = Settings::default();
        theme::apply(ctx, settings.dark);
        ctx.options_mut(|o| {
            // Ctrl+Q and Ctrl+plus/minus belong to the terminal.
            o.quit_shortcuts.clear();
            o.zoom_with_keyboard = false;
        });
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("the system can start threads");
        let (inbox, messages) = std::sync::mpsc::channel();
        Self {
            runtime,
            inbox,
            messages,
            vault_path,
            vault: None,
            company: Company::default(),
            update: Default::default(),
            releases: update::RELEASES.into(),
            settings,
            gate: Gate::default(),
            tabs: Vec::new(),
            next_tab: 1,
            layout: Layout::Single,
            panes: [None; 4],
            active: 0,
            split: egui::vec2(0.5, 0.5),
            multi: false,
            multi_behind: false,
            sync_scroll: false,
            side: Some(Side::Sessions),
            filter: String::new(),
            quick: String::new(),
            focus_quick: false,
            dialogs: VecDeque::new(),
            dialog_fresh: true,
            actions: Vec::new(),
            toast: None,
            edits: Vec::new(),
            edit_dir: None,
            edits_checked: Instant::now(),
            find: None,
            focus_terminal: false,
            terminal_focused: false,
            was_focused: false,
            save_at: None,
            recording: None,
            last_input: Instant::now(),
            clipboard: None,
            leaving: false,
            shot: screenshot.map(|path| Shot { path, frame: 0, done: Default::default() }),
            #[cfg(feature = "devtools")]
            script: None,
            #[cfg(feature = "devtools")]
            script_frame: 0,
        }
    }

    pub fn say(&mut self, text: impl Into<String>) {
        self.toast = Some((text.into(), Instant::now()));
    }

    pub fn tab(&self, id: u64) -> Option<&Tab> {
        self.tabs.iter().find(|t| t.id == id)
    }

    pub fn tab_mut(&mut self, id: u64) -> Option<&mut Tab> {
        self.tabs.iter_mut().find(|t| t.id == id)
    }

    pub fn active_id(&self) -> Option<u64> {
        self.panes[self.active]
    }

    pub fn active_tab(&self) -> Option<&Tab> {
        self.tab(self.active_id()?)
    }

    pub fn ask(&mut self, dialog: Dialog) {
        if self.dialogs.is_empty() {
            self.dialog_fresh = true;
        }
        self.dialogs.push_back(dialog);
    }

    // ---- vault ----

    pub fn unlock(&mut self, ctx: &egui::Context, vault: Vault) {
        self.settings = vault.data.settings.clone();
        if self.tabs.is_empty() {
            self.recording = self.record_folder();
        }
        self.vault_path = vault.path().to_owned();
        self.vault = Some(vault);
        self.gate = Gate::default();
        self.last_input = Instant::now();
        self.focus_terminal = true;
        theme::apply(ctx, self.settings.dark);
        // Once each time the program runs, not at every unlock.
        if self.settings.check_updates && self.update == update::State::Unknown {
            self.check_update(ctx);
        }
    }

    fn check_update(&mut self, ctx: &egui::Context) {
        if self.update == update::State::Checking {
            return;
        }
        self.update = update::State::Checking;
        let releases = self.releases.clone();
        let work = company::off_thread(move || update::check(&releases, env!("CARGO_PKG_VERSION")));
        self.pick(ctx, async move {
            Some(Message::Update(work.await.unwrap_or_else(|e| update::State::Failed(e.to_string()))))
        });
    }

    pub fn lock(&mut self) {
        if self.save_at.is_some() {
            self.save_vault();
        }
        self.vault = None;
        self.company_leave();
        self.gate = Gate::default();
        // Nothing secret stays in memory: reconnecting looks it up again after unlocking.
        for t in &mut self.tabs {
            t.bookmark.password.clear();
            t.bookmark.key_text.clear();
            t.bookmark.passphrase.clear();
        }
        self.dialogs.retain(|d| d.survives_lock());
    }

    pub fn save_vault(&mut self) {
        self.save_at = None;
        let Some(vault) = &mut self.vault else { return };
        vault.data.settings = self.settings.clone();
        if let Err(e) = vault.save() {
            self.say(e.to_string());
        }
    }

    /// Names a saved session: in the vault and on its open tabs, but for those with a name of their own.
    pub(crate) fn name_session(&mut self, id: u64, name: &str) {
        if let Some(b) = self.vault.as_mut().and_then(|v| v.data.bookmarks.iter_mut().find(|b| b.id == id)) {
            b.name = name.to_owned();
        }
        for t in self.tabs.iter_mut().filter(|t| t.bookmark.id == id) {
            t.bookmark.name = name.to_owned();
        }
        self.save_vault();
    }

    // ---- the company's Vault ----

    /// A saved session, or a server from the company's list.
    fn session(&self, id: u64) -> Option<Bookmark> {
        let saved = self.vault.as_ref()?.bookmark(id);
        saved.or_else(|| self.company.servers.iter().find(|b| b.id == id)).cloned()
    }

    /// Runs `work` and brings its news back, unless something newer was asked meanwhile.
    fn company_work(
        &mut self,
        ctx: &egui::Context,
        work: impl std::future::Future<Output = anyhow::Result<CompanyNews>> + Send + 'static,
    ) -> tokio::task::AbortHandle {
        self.company_stop();
        self.company.busy = true;
        self.company.error.clear();
        let (round, inbox, ctx) = (self.company.round, self.inbox.clone(), ctx.clone());
        let task = self.runtime.spawn(async move {
            let news = work.await.unwrap_or_else(|e| CompanyNews::Failed(crate::ssh::describe(&e)));
            inbox.send(Message::Company(round, news)).ok();
            ctx.request_repaint();
        });
        task.abort_handle()
    }

    /// Gives up on what is being asked.
    pub(crate) fn company_stop(&mut self) {
        self.company.round += 1;
        self.company.busy = false;
        if let Some(task) = self.company.browser.take() {
            task.abort();
        }
    }

    pub fn company_enter(&mut self, ctx: &egui::Context, config: company::Config, secret: zeroize::Zeroizing<String>) {
        if config.method == Method::Oidc {
            let task = self.company_work(ctx, async move {
                let open = |address: &str| {
                    open::that_detached(address).map_err(|e| anyhow::anyhow!(trf!("não foi possível abrir o navegador: {e}", "could not open the browser: {e}")))
                };
                company::sign_in_with_browser(config, open).await.map(CompanyNews::Entered)
            });
            self.company.browser = Some(task);
        } else {
            self.company_work(ctx, company::off_thread(move || {
                company::sign_in(&config, &secret).map(CompanyNews::Entered)
            }));
        }
    }

    fn company_refresh(&mut self, ctx: &egui::Context) {
        if let Some(session) = self.company.session.clone() {
            self.company_work(ctx, company::off_thread(move || session.servers().map(CompanyNews::Servers)));
        }
    }

    /// Forgets the sign-in here and ends it at the Vault. Open terminals go on.
    pub(crate) fn company_leave(&mut self) {
        self.company_stop();
        let round = self.company.round;
        if let Some(session) = std::mem::take(&mut self.company).session {
            std::thread::spawn(move || session.sign_out());
        }
        self.company.round = round;
    }

    fn company_news(&mut self, ctx: &egui::Context, round: u64, news: CompanyNews) {
        if round != self.company.round {
            // The person gave up, but the Vault had already let them in.
            if let CompanyNews::Entered(session) = news {
                std::thread::spawn(move || session.sign_out());
            }
            return;
        }
        self.company.busy = false;
        self.company.browser = None;
        match news {
            CompanyNews::Entered(session) => {
                self.company_leave();
                self.company.session = Some(session);
                if matches!(self.dialogs.front(), Some(Dialog::Company(_))) {
                    self.dialogs.pop_front();
                    self.dialog_fresh = true;
                }
                self.side = Some(Side::Sessions);
                self.company_refresh(ctx);
            }
            CompanyNews::Servers(found) => {
                self.company.servers = found.list;
                self.company.broken = found.broken;
                self.company.servers.sort_by_key(|b| b.title().to_lowercase());
            }
            CompanyNews::Failed(why) => self.company.error = why,
        }
    }

    /// The Vault no longer takes our sign-in: back to the start, keeping the open terminals.
    fn company_watch(&mut self) {
        if self.company.session.as_ref().is_some_and(company::Session::expired) {
            self.company_leave();
            self.company.error = tr!("A sua entrada venceu. Entre de novo.", "Your sign-in expired. Sign in again.").into();
        }
    }

    /// Settings can change many times a second (zooming); they are written a moment later.
    pub(crate) fn save_soon(&mut self) {
        self.save_at.get_or_insert(Instant::now() + Duration::from_secs(1));
    }

    // ---- keeping the output ----

    /// Where sessions are recorded now, if they are.
    fn record_folder(&self) -> Option<PathBuf> {
        let s = &self.settings;
        s.record.then(|| record::folder(&s.record_folder).unwrap_or_else(record::usual_folder))
    }

    fn record_plan(&self, name: String) -> Option<Plan> {
        self.record_folder().map(|folder| Plan { folder, name })
    }

    /// Brings open sessions in line once the settings are closed.
    fn watch_recording(&mut self) {
        if self.vault.is_none() || self.dialogs.iter().any(|d| matches!(d, Dialog::Settings(_))) {
            return;
        }
        let now = self.record_folder();
        if now != self.recording {
            self.recording = now;
            for t in &self.tabs {
                t.send(Command::Record(self.record_plan(t.title())));
            }
        }
    }

    // ---- taking the vault elsewhere ----

    fn export_vault(&mut self, to: &Path) {
        self.save_at = None;
        let Some(vault) = &mut self.vault else { return self.say(tr!("O cofre está bloqueado.", "The vault is locked.")) };
        vault.data.settings = self.settings.clone();
        match vault.export(to) {
            Ok(()) => self.say(trf!(
                "Cofre exportado para {}. Ele abre com a mesma senha mestra.",
                "Vault exported to {}. It opens with the same master password.",
                to.display()
            )),
            Err(e) => self.say(e.to_string()),
        }
    }

    /// Joins another vault's sessions to this one. Returns what to tell the person.
    pub(crate) fn import_vault(&mut self, from: &Path, password: &str, replace: bool) -> Result<String, String> {
        let other = Vault::open(from, password).map_err(|e| match e {
            VaultError::WrongPassword => tr!("Essa senha não abre o cofre do arquivo.", "This password does not open the vault in the file.").to_owned(),
            VaultError::Damaged => tr!(
                "Esse arquivo não é um cofre do MAO-SSHClient, ou está danificado.",
                "This file is not a MAO-SSHClient vault, or it is damaged."
            )
            .to_owned(),
            e => e.to_string(),
        })?;
        let vault = self.vault.as_mut().ok_or(tr!("O cofre está bloqueado.", "The vault is locked."))?;
        vault.data.settings = self.settings.clone();
        let done = vault.merge(&other.data, replace).map_err(|e| e.to_string())?;
        let count = |n: usize, one: &str, many: &str| match n {
            0 => None,
            1 => Some(format!("1 {one}")),
            n => Some(format!("{n} {many}")),
        };
        let parts: Vec<String> = [
            count(done.added, tr!("sessão nova", "new session"), tr!("sessões novas", "new sessions")),
            count(done.replaced, tr!("trocada", "replaced"), tr!("trocadas", "replaced")),
            count(
                done.kept,
                tr!("diferente, mantida a daqui", "different, kept the one here"),
                tr!("diferentes, mantidas as daqui", "different, kept the ones here"),
            ),
            count(done.same, tr!("já existia igual", "already existed"), tr!("já existiam iguais", "already existed")),
        ]
        .into_iter()
        .flatten()
        .collect();
        Ok(if parts.is_empty() {
            tr!("Esse cofre não tem sessões.", "This vault has no sessions.").into()
        } else {
            trf!("Importado: {}.", "Imported: {}.", parts.join("; "))
        })
    }

    /// Asks for the password of a picked vault: to join it, or to begin with it.
    pub fn offer_import(&mut self, from: PathBuf) {
        if self.vault.is_some() {
            self.dialogs.retain(|d| !matches!(d, Dialog::Settings(_)));
            self.ask(Dialog::Import(Import::new(from)));
        } else if !self.vault_path.exists() {
            self.gate = Gate { import: Some(from), ..Gate::default() };
        }
    }

    pub(crate) fn pick_vault(&self, ctx: &egui::Context) {
        let file = rfd::AsyncFileDialog::new().set_title(tr!("Qual cofre importar?", "Which vault to import?"))
            .add_filter(tr!("Cofre", "Vault"), &["json"]).pick_file();
        self.pick(ctx, async move { file.await.map(|f| Message::VaultPicked(f.path().to_owned())) });
    }

    // ---- connections ----

    fn target(&self, mut bookmark: Bookmark, depth: usize) -> Result<Target, String> {
        let vault = self.vault.as_ref().ok_or(tr!("O cofre está bloqueado.", "The vault is locked."))?;
        if let Some(name) = vault.key_name(&bookmark.key_text) {
            bookmark.key_name = name;
        }
        let jump = match bookmark.jump.and_then(|id| vault.bookmark(id)) {
            Some(_) if depth >= 5 => return Err(tr!("Os servidores de salto formam um círculo.", "The jump hosts form a loop.").into()),
            Some(b) if b.kind != Kind::Ssh => {
                return Err(trf!(
                    "O servidor de salto “{}” não é mais uma sessão SSH. Escolha outro ao editar a sessão.",
                    "The jump host “{}” is no longer an SSH session. Choose another one by editing the session.",
                    b.title()
                ))
            }
            Some(b) => Some(Box::new(self.target(b.clone(), depth + 1)?)),
            None => None,
        };
        let known = vault.data.known_hosts.clone();
        let company = match bookmark.company {
            Some(_) => Some(self.company.session.clone().ok_or(tr!(
                "Entre no Vault da empresa para usar este servidor.",
                "Sign in to the company's Vault to use this server."
            ))?),
            None => None,
        };
        let record = self.record_plan(bookmark.title());
        Ok(Target { bookmark, jump, known, keepalive: self.settings.keepalive, company, record })
    }

    pub fn connect(&mut self, ctx: &egui::Context, bookmark: Bookmark) {
        let target = match self.target(bookmark, 0) {
            Ok(t) => t,
            Err(e) => return self.say(e),
        };
        let id = self.next_tab;
        self.next_tab += 1;
        let mut tab = Tab::open(id, target, self.settings.scrollback, &self.runtime, &self.inbox, ctx);
        // Opened with MultiCast out of sight, it doesn't join unasked.
        tab.in_multi = !self.multi_behind;
        self.tabs.push(tab);
        let shown = self.layout.panes();
        // In a split, a new connection takes the first empty pane.
        if self.panes[self.active].is_some() {
            if let Some(empty) = self.panes[..shown].iter().position(Option::is_none) {
                self.active = empty;
            }
        }
        self.panes[self.active] = Some(id);
        self.focus_terminal = true;
    }

    fn reconnect(&mut self, ctx: &egui::Context, id: u64) {
        let Some(tab) = self.tab(id) else { return };
        if matches!(tab.state, State::Connecting(_)) {
            return;
        }
        let snapshot = tab.bookmark.clone();
        let current = self.session(snapshot.id);
        match self.target(current.unwrap_or(snapshot), 0) {
            Ok(target) => {
                let (runtime, inbox) = (&self.runtime, &self.inbox);
                let tab = self.tabs.iter_mut().find(|t| t.id == id).expect("found above");
                tab.send(Command::Close);
                tab.connect(target, runtime, inbox, ctx);
                self.focus_terminal = true;
            }
            Err(e) => self.say(e),
        }
    }

    pub fn select(&mut self, id: u64) {
        // One that was taken off the MultiCast screen shows alone, in front of it.
        if self.multi && self.tab(id).is_some_and(|t| !t.in_multi) {
            self.multi = false;
            self.multi_behind = true;
        }
        match self.panes[..self.layout.panes()].iter().position(|p| *p == Some(id)) {
            Some(pane) => self.active = pane,
            None => self.panes[self.active] = Some(id),
        }
        self.focus_terminal = true;
    }

    /// Chosen in the tab bar: a session of the MultiCast behind brings its screen back.
    fn select_tab(&mut self, id: u64) {
        self.select(id);
        self.multi_return();
    }

    fn multi_return(&mut self) {
        if self.multi_behind && self.active_tab().is_some_and(|t| t.in_multi) {
            self.multi_behind = false;
            self.multi = true;
        }
    }

    fn close(&mut self, id: u64) {
        let Some(index) = self.tabs.iter().position(|t| t.id == id) else { return };
        let was_active = self.active_id() == Some(id);
        self.tabs.remove(index);
        self.dialogs.retain(|d| d.tab() != Some(id));
        self.edits.retain(|e| e.tab != id);
        let shown = self.layout.panes();
        if let Some(pane) = self.panes.iter().position(|p| *p == Some(id)) {
            // The neighbour that isn't on screen yet takes the place.
            let order = self.tabs[index..].iter().chain(self.tabs[..index].iter().rev());
            let next = order.map(|t| t.id).find(|t| !self.panes[..shown].contains(&Some(*t)));
            self.panes[pane] = next;
        }
        if self.tabs.len() < 2 || !self.tabs.iter().any(|t| t.in_multi) {
            self.multi = false;
            self.multi_behind = false;
        }
        if was_active {
            self.multi_return();
        }
        self.multi_keyboard();
        self.focus_terminal = true;
    }

    /// Only a terminal on the screen can have the keyboard: in MultiCast, one of its sessions.
    fn multi_keyboard(&mut self) {
        let on_screen = |id: Option<u64>| self.tabs.iter().any(|t| Some(t.id) == id && t.in_multi);
        if !self.multi || on_screen(self.active_id()) {
            return;
        }
        let pane = self.panes[..self.layout.panes()].iter().position(|p| on_screen(*p));
        let first = self.tabs.iter().find(|t| t.in_multi).map(|t| t.id);
        match pane {
            Some(pane) => self.active = pane,
            None => self.panes[self.active] = first,
        }
    }

    fn multi_member(&mut self, id: u64, on: bool) {
        // The last one stays: a screen without terminals is no use.
        if !on && self.tabs.iter().filter(|t| t.in_multi).count() < 2 {
            return;
        }
        if let Some(tab) = self.tab_mut(id) {
            tab.in_multi = on;
            tab.multi |= on;
        }
        self.multi_return();
        self.multi_keyboard();
        self.focus_terminal = true;
    }

    /// As in the original: panes take the open terminals in order and the first one is active.
    pub fn set_layout(&mut self, layout: Layout) {
        let current = self.active_id();
        self.layout = layout;
        self.multi = false;
        self.multi_behind = false;
        self.panes = [None; 4];
        if layout == Layout::Single {
            self.panes[0] = current.or(self.tabs.first().map(|t| t.id));
        } else {
            for (pane, tab) in self.panes[..layout.panes()].iter_mut().zip(&self.tabs) {
                *pane = Some(tab.id);
            }
        }
        self.active = 0;
        self.split = egui::vec2(0.5, 0.5);
        self.focus_terminal = true;
    }

    fn toggle_multi(&mut self) {
        if self.multi {
            self.multi = false;
        } else if self.tabs.iter().filter(|t| t.connected()).count() < 2 {
            self.say(tr!(
                "O MultiCast precisa de pelo menos duas conexões abertas.",
                "MultiCast needs at least two open connections."
            ));
        } else {
            // Those left were all taken off: start over with everyone.
            if !self.tabs.iter().any(|t| t.in_multi) {
                self.tabs.iter_mut().for_each(|t| t.in_multi = true);
            }
            self.multi = true;
            self.multi_behind = false;
            self.multi_keyboard();
        }
        self.focus_terminal = true;
    }

    // ---- messages from connections ----

    fn receive(&mut self, ctx: &egui::Context) {
        while let Ok(message) = self.messages.try_recv() {
            match message {
                Message::Session(id, attempt, event) => {
                    if self.tab(id).is_some_and(|t| t.attempt == attempt) {
                        self.session_event(id, event);
                    }
                }
                Message::UploadPicked(id, files) => self.upload(id, files),
                Message::DownloadPicked(id, files, to) => {
                    let keep_dates = self.settings.keep_dates;
                    if let Some(tab) = self.tab(id) {
                        tab.sftp(SftpCommand::Download { files, to, keep_dates });
                    }
                }
                Message::KeyPicked { name, text } => {
                    if let Some(Dialog::Editor(e)) = self.dialogs.front_mut() {
                        e.set_key(name, text);
                    }
                }
                Message::SaveOutput(id, path) => {
                    let Some(tab) = self.tab(id) else { continue };
                    let text = tab.terminal.lock().unwrap().all_text();
                    match std::fs::write(&path, text) {
                        Ok(()) => self.say(trf!("Saída salva em {}", "Output saved to {}", path.display())),
                        Err(e) => self.say(trf!("Não foi possível salvar: {e}", "Could not save: {e}")),
                    }
                }
                Message::SaveOutputs(texts, folder) => {
                    let saved: std::io::Result<Vec<_>> =
                        texts.iter().map(|(name, text)| record::save(&folder, name, text)).collect();
                    match saved {
                        Ok(files) => self.say(trf!(
                            "{} arquivos salvos em {}",
                            "{} files saved to {}",
                            files.len(),
                            folder.display()
                        )),
                        Err(e) => self.say(trf!("Não foi possível salvar: {e}", "Could not save: {e}")),
                    }
                }
                Message::RecordFolder(folder) => {
                    self.settings.record_folder = folder.display().to_string();
                    self.save_soon();
                }
                Message::VaultExport(to) => self.export_vault(&to),
                Message::VaultPicked(from) => {
                    self.offer_import(from);
                }
                Message::Update(state) => {
                    // In Settings the answer shows beside the button.
                    let settings = self.dialogs.iter().any(|d| matches!(d, Dialog::Settings(_)));
                    if let (update::State::Newer(v), false) = (&state, settings) {
                        self.say(trf!(
                            "A versão {v} está disponível. Use o botão Atualizar, no alto da janela.",
                            "Version {v} is available. Use the Update button at the top of the window."
                        ));
                    }
                    self.update = state;
                }
                Message::Company(round, news) => self.company_news(ctx, round, news),
                Message::CaPicked(text) => {
                    if let Some(Dialog::Company(form)) = self.dialogs.front_mut() {
                        form.set_ca(text);
                    }
                }
                Message::Error(e) => self.say(e),
            }
        }
        self.company_watch();
        // Titles and clipboard requests set by programs in the terminal.
        let active = self.active_id();
        for t in &mut self.tabs {
            let outbox = t.terminal.lock().unwrap().outbox.clone();
            let copied = outbox.lock().unwrap().clipboard.take();
            if let Some(text) = copied.filter(|_| Some(t.id) == active) {
                ctx.copy_text(text);
            }
        }
    }

    /// The name and everything on the screen of each of these tabs.
    fn outputs(&self, ids: &[u64]) -> Vec<(String, String)> {
        let tabs = ids.iter().filter_map(|id| self.tab(*id));
        tabs.map(|t| (t.title(), t.terminal.lock().unwrap().all_text())).collect()
    }

    fn session_event(&mut self, id: u64, event: Event) {
        let follow = self.settings.follow_folder;
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) else { return };
        match event {
            Event::Status(text) => {
                if matches!(tab.state, State::Connecting(_)) {
                    tab.state = State::Connecting(text);
                }
            }
            Event::Host(q) => self.ask(Dialog::Host(id, q)),
            Event::Secret(q) => {
                let values = vec![String::new(); q.fields.len()];
                self.ask(Dialog::Secret(id, q, values));
            }
            Event::TypedPassword(password) => {
                let ours = tab.bookmark.id == 0 || tab.bookmark.auth == AuthKind::Password;
                if ours && tab.bookmark.company.is_none() {
                    // The tab's name goes to the vault only with a session that isn't there yet.
                    let name = tab.name.clone().filter(|_| tab.bookmark.id == 0).unwrap_or_default();
                    self.ask(Dialog::SavePassword(id, password, name));
                }
            }
            Event::Kex(kex) => tab.kex = Some(kex),
            Event::Connected => {
                tab.state = State::Connected;
                if follow {
                    tab.send(Command::FollowFolder(true));
                }
            }
            Event::Folder(folder) => {
                if follow {
                    tab.sftp(SftpCommand::List(folder.as_str().into()));
                }
            }
            Event::Closed(why) => {
                tab.seen = false;
                // Leaves any full-screen program's modes, then says why and which keys do what.
                let reason = why.as_ref().map(|w| format!("\x1b[91m{w}\x1b[0m\r\n")).unwrap_or_default();
                let text = trf!(
                    "\x1b[?1049l\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?2004l\x1b[?1l\x1b[0m\x1b[?25h\r\n\
                     {reason}\x1b[1;33mConexão encerrada\x1b[0m\r\n\
                     \x20   - \x1b[1;36mEnter\x1b[0m/\x1b[1;36mEspaço\x1b[0m fecha a aba\r\n\
                     \x20   - \x1b[1;36mR\x1b[0m conecta de novo\r\n\
                     \x20   - \x1b[1;36mS\x1b[0m guarda o que apareceu aqui num arquivo\r\n",
                    "\x1b[?1049l\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?2004l\x1b[?1l\x1b[0m\x1b[?25h\r\n\
                     {reason}\x1b[1;33mConnection closed\x1b[0m\r\n\
                     \x20   - \x1b[1;36mEnter\x1b[0m/\x1b[1;36mSpace\x1b[0m closes the tab\r\n\
                     \x20   - \x1b[1;36mR\x1b[0m connects again\r\n\
                     \x20   - \x1b[1;36mS\x1b[0m keeps what appeared here in a file\r\n"
                );
                tab.terminal.lock().unwrap().feed(text.as_bytes());
                tab.state = State::Ended(why);
            }
            Event::Output => {}
            Event::RecordFailed(why) => self.say(why),
            Event::Sftp(event) => self.sftp_event(id, event),
        }
    }

    fn sftp_event(&mut self, id: u64, event: SftpEvent) {
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) else { return };
        match event {
            SftpEvent::Unavailable(why) => tab.files.unavailable = Some(why),
            SftpEvent::Listing { path, entries } => tab.files.show(path, entries),
            SftpEvent::Started(t) => tab.files.transfers.push(t),
            SftpEvent::Progress => {}
            SftpEvent::Changed(folder) => {
                if tab.files.path.as_ref().is_some_and(|p| p.as_bytes() == folder.as_bytes()) {
                    tab.refresh_files();
                }
            }
            SftpEvent::Failed(why) => {
                if let Some(path) = &tab.files.path {
                    tab.files.path_text = path.to_string();
                }
                self.say(why);
            }
            SftpEvent::Conflict(c) => self.ask(Dialog::Conflict(id, c)),
            SftpEvent::IsFile(file) => match self.edit_folder() {
                Ok(to) => {
                    if let Some(tab) = self.tab(id) {
                        tab.sftp(SftpCommand::Fetch { file, to });
                    }
                }
                Err(e) => self.say(trf!(
                    "Não foi possível criar a pasta temporária: {e}",
                    "Could not create the temporary folder: {e}"
                )),
            },
            SftpEvent::Fetched { file, local } => {
                let modified = std::fs::metadata(&local).and_then(|m| m.modified()).ok();
                match open_file(&local) {
                    Ok(()) => self.edits.push(Edit { tab: id, remote: file, local, modified }),
                    Err(e) => self.say(e),
                }
            }
        }
    }

    pub fn upload(&mut self, id: u64, files: Vec<PathBuf>) {
        let keep_dates = self.settings.keep_dates;
        let Some(tab) = self.tab(id) else { return };
        match &tab.files.path {
            Some(to) => tab.sftp(SftpCommand::Upload { files, to: to.clone(), keep_dates }),
            None => self.say(tr!(
                "A transferência de arquivos não está disponível nesta conexão.",
                "File transfer is not available on this connection."
            )),
        }
    }

    // ---- editing remote files ----

    /// A new private folder for each opened file, so equal names never meet.
    fn edit_folder(&mut self) -> std::io::Result<PathBuf> {
        let base = match &self.edit_dir {
            Some(d) => d.clone(),
            None => {
                let dir = std::env::temp_dir().join(format!("mao-sshclient-{:016x}", rand::random::<u64>()));
                private_dir(&dir)?;
                self.edit_dir = Some(dir.clone());
                dir
            }
        };
        let dir = base.join(format!("{:08x}", rand::random::<u32>()));
        private_dir(&dir)?;
        Ok(dir)
    }

    fn watch_edits(&mut self, ctx: &egui::Context) {
        if self.edits.is_empty() {
            return;
        }
        ctx.request_repaint_after(Duration::from_secs(1));
        if self.edits_checked.elapsed() < Duration::from_secs(1) {
            return;
        }
        self.edits_checked = Instant::now();
        let mut changed = Vec::new();
        for e in &mut self.edits {
            let now = std::fs::metadata(&e.local).and_then(|m| m.modified()).ok();
            if now.is_some() && now != e.modified {
                e.modified = now;
                changed.push((e.tab, e.remote.clone(), e.local.clone()));
            }
        }
        for (tab, remote, local) in changed {
            let asked = self.dialogs.iter().any(|d| matches!(d, Dialog::Edited(_, _, l) if *l == local));
            if !asked {
                self.ask(Dialog::Edited(tab, remote, local));
            }
        }
    }

    // ---- keyboard ----

    fn read_clipboard(&mut self) -> Option<String> {
        if self.clipboard.is_none() {
            self.clipboard = arboard::Clipboard::new().ok();
        }
        self.clipboard.as_mut()?.get_text().ok().filter(|t| !t.is_empty())
    }

    fn paste(&mut self) {
        let Some(text) = self.read_clipboard() else { return };
        let lines = text.trim_end_matches(['\r', '\n']).contains('\n') || text.ends_with('\n');
        if lines && self.settings.confirm_multiline_paste {
            self.ask(Dialog::Paste(text));
        } else {
            self.deliver(&Input::Paste(text));
        }
    }

    /// To the active terminal, or to every included one in MultiCast.
    pub(crate) fn deliver(&self, input: &Input) {
        if self.multi {
            self.tabs.iter().filter(|t| t.casts()).for_each(|t| t.input(input));
        } else if let Some(t) = self.active_tab() {
            t.input(input);
        }
    }

    /// The ended sessions the keys are for; none while what is typed still goes to a server.
    fn ended_tabs(&self, active: u64) -> Vec<u64> {
        let typed = self.tabs.iter().filter(|t| if self.multi { t.casts() } else { t.id == active });
        all_ended(typed.map(|t| (t.id, matches!(t.state, State::Ended(_)))))
    }

    fn keyboard(&mut self, ctx: &egui::Context) {
        if self.vault.is_none() || !self.dialogs.is_empty() {
            return;
        }
        let actions = &mut self.actions;
        ctx.input_mut(|i| {
            i.events.retain(|e| match e {
                UiEvent::Key { key, pressed: true, modifiers, .. } => match shortcut(*key, *modifiers) {
                    Some(action) => {
                        actions.push(action);
                        false
                    }
                    None => true,
                },
                _ => true,
            })
        });
        let Some(active) = self.active_id() else { return };
        if !ctx.memory(|m| m.has_focus(terminal_id(active))) {
            return;
        }
        let (events, held) = ctx.input(|i| (i.events.clone(), i.modifiers));
        let ended = self.ended_tabs(active);
        for e in events {
            match e {
                UiEvent::Text(text) => {
                    if !ended.is_empty() {
                        // `ended_key` answers these.
                    } else if held.alt && !held.ctrl && !cfg!(target_os = "macos") {
                        self.deliver(&Input::Text(format!("\x1b{text}")));
                    } else {
                        self.deliver(&Input::Text(text));
                    }
                }
                UiEvent::Ime(egui::ImeEvent::Commit(text)) => self.deliver(&Input::Text(text)),
                UiEvent::Key { key, pressed: true, modifiers: m, repeat, .. } => {
                    if !ended.is_empty() {
                        // A key still held down from before the end doesn't count.
                        if !repeat {
                            self.actions.extend(ended_key(key, m, &ended));
                        }
                    } else if key == Key::V && m.ctrl && !m.alt && self.settings.ctrl_v_pastes {
                        self.actions.push(Action::Paste);
                    } else if m.shift && !m.ctrl && matches!(key, Key::PageUp | Key::PageDown) {
                        if let Some(t) = self.tab(active) {
                            let mut t = t.terminal.lock().unwrap();
                            let page = t.size().1 as i32 - 1;
                            t.scroll_lines(if key == Key::PageUp { page } else { -page });
                        }
                    } else if !m.mac_cmd {
                        self.deliver(&Input::Key(key, m));
                    }
                }
                _ => {}
            }
        }
    }

    // ---- actions ----

    pub fn act(&mut self, ctx: &egui::Context, action: Action) {
        let active = self.active_id();
        match action {
            Action::NewSession => {
                let folder = String::new();
                self.ask(Dialog::Editor(Box::new(Editor::new(Bookmark { port: 22, folder, ..Default::default() }))));
            }
            Action::Edit(id) => {
                if let Some(b) = self.vault.as_ref().and_then(|v| v.bookmark(id)).cloned() {
                    self.ask(Dialog::Editor(Box::new(Editor::new(b))));
                }
            }
            Action::Copy(id) => {
                if let Some(mut b) = self.vault.as_ref().and_then(|v| v.bookmark(id)).cloned() {
                    b.name = trf!("{} (cópia)", "{} (copy)", b.title());
                    b.id = 0;
                    self.ask(Dialog::Editor(Box::new(Editor::new(b))));
                }
            }
            Action::Remove(id) => self.ask(Dialog::RemoveBookmark(id)),
            Action::Open(id) => {
                if let Some(b) = self.session(id) {
                    self.connect(ctx, b);
                }
            }
            Action::Company => {
                let config = self.vault.as_ref().map(|v| v.data.company.clone()).unwrap_or_default();
                self.company.error.clear();
                self.ask(Dialog::Company(Box::new(CompanyForm::new(config))));
            }
            Action::CompanyRefresh => self.company_refresh(ctx),
            Action::CompanyLeave => self.company_leave(),
            Action::OpenFolder(folder, company) => {
                let list = if company {
                    self.company.servers.as_slice()
                } else {
                    self.vault.as_ref().map(|v| v.data.bookmarks.as_slice()).unwrap_or_default()
                };
                let all: Vec<Bookmark> = list.iter().filter(|b| b.folder == folder).cloned().collect();
                for b in all {
                    self.connect(ctx, b);
                }
            }
            Action::QuickConnect => self.quick_connect(ctx),
            Action::FocusQuick => self.focus_quick = true,
            Action::Select(id) => self.select_tab(id),
            Action::Step(by) => {
                let ids: Vec<u64> = self.tabs.iter().filter(|t| !self.multi || t.in_multi).map(|t| t.id).collect();
                if let Some(i) = ids.iter().position(|id| Some(*id) == active) {
                    let next = (i as i32 + by).rem_euclid(ids.len() as i32) as usize;
                    self.select_tab(ids[next]);
                }
            }
            Action::Close(id) => {
                let busy = self.tab(id).is_some_and(|t| t.files.transfers.iter().any(|t| t.active()));
                if busy {
                    self.ask(Dialog::CloseBusy(id));
                } else {
                    self.close(id);
                }
            }
            Action::CloseActive => {
                if let Some(id) = active {
                    self.act(ctx, Action::Close(id));
                }
            }
            Action::CloseOthers(id) => {
                let others: Vec<u64> = self.tabs.iter().map(|t| t.id).filter(|t| *t != id).collect();
                for other in others {
                    self.act(ctx, Action::Close(other));
                }
                self.select(id);
            }
            Action::Reconnect(id) => self.reconnect(ctx, id),
            Action::DuplicateActive => {
                if let Some(id) = active {
                    self.act(ctx, Action::Duplicate(id));
                }
            }
            Action::Duplicate(id) => {
                if let Some(b) = self.tab(id).map(|t| t.bookmark.clone()) {
                    let saved = self.session(b.id);
                    self.connect(ctx, saved.unwrap_or(b));
                }
            }
            Action::SaveTab(id) => {
                if let Some(b) = self.tab(id).map(|t| Bookmark { name: t.given_name(), ..t.bookmark.clone() }) {
                    self.ask(Dialog::Editor(Box::new(Editor::from_tab(id, b))));
                }
            }
            Action::RenameTab(id) => {
                if let Some(name) = self.tab(id).map(|t| t.given_name()) {
                    self.ask(Dialog::Name(id, NameKind::Tab, name));
                }
            }
            Action::ColorTab(id, color) => {
                if let Some(tab) = self.tab_mut(id) {
                    tab.color = color;
                }
                self.focus_terminal = true;
            }
            Action::MoveTab(id, to) => {
                if let Some(from) = self.tabs.iter().position(|t| t.id == id) {
                    let tab = self.tabs.remove(from);
                    self.tabs.insert(to.min(self.tabs.len()), tab);
                }
                self.focus_terminal = true;
            }
            Action::RenameSaved(id) => {
                if let Some(name) = self.vault.as_ref().and_then(|v| v.bookmark(id)).map(|b| b.name.clone()) {
                    self.ask(Dialog::Name(0, NameKind::Saved(id), name));
                }
            }
            Action::RenameActive => {
                if let Some(id) = active {
                    self.act(ctx, Action::RenameTab(id));
                }
            }
            Action::Layout(layout) => self.set_layout(layout),
            Action::Multi => self.toggle_multi(),
            Action::MultiAll(on) => self.tabs.iter_mut().filter(|t| t.in_multi).for_each(|t| t.multi = on),
            Action::MultiInvert => self.tabs.iter_mut().filter(|t| t.in_multi).for_each(|t| t.multi = !t.multi),
            Action::MultiMember(id, on) => self.multi_member(id, on),
            Action::Side(side) => self.side = if self.side == Some(side) { None } else { Some(side) },
            Action::Sidebar => {
                self.side = if self.side.is_some() { None } else { Some(Side::Sessions) }
            }
            Action::Fullscreen => {
                let on = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(!on));
            }
            Action::SaveOutput => self.act(ctx, Action::SaveOutputs(active.into_iter().collect())),
            Action::SaveOutputs(ids) => {
                let title = tr!("Salvar a saída do terminal", "Save the terminal output");
                let dialog = rfd::AsyncFileDialog::new().set_title(title);
                match ids[..] {
                    [] => {}
                    [id] => {
                        let dialog = dialog.set_file_name("terminal.txt").save_file();
                        self.pick(ctx, async move {
                            dialog.await.map(|f| Message::SaveOutput(id, f.path().to_owned()))
                        });
                    }
                    // Several: one folder, with a file for each.
                    _ => {
                        let title = tr!("Pasta para salvar a saída de cada terminal", "Folder for the output of each terminal");
                        // Taken now: the tabs may be closed before the folder is chosen.
                        let texts = self.outputs(&ids);
                        let dialog = dialog.set_title(title).pick_folder();
                        self.pick(ctx, async move {
                            dialog.await.map(|f| Message::SaveOutputs(texts, f.path().to_owned()))
                        });
                    }
                }
            }
            Action::CopyText => {
                if let Some(text) = self.active_tab().and_then(|t| t.terminal.lock().unwrap().selected_text()) {
                    ctx.copy_text(text);
                }
            }
            Action::Paste => self.paste(),
            Action::Find => self.find = Some(Find { fresh: true, ..Default::default() }),
            Action::Zoom(by) => {
                let size = if by == 0.0 { Settings::default().font_size } else { self.settings.font_size + by };
                self.settings.font_size = size.clamp(6.0, 120.0);
                self.save_soon();
            }
            Action::Settings => self.ask(Dialog::Settings(Default::default())),
            Action::Help => self.ask(Dialog::Help),
            Action::Lock => self.lock(),
            Action::CheckUpdate => self.check_update(ctx),
            Action::GetUpdate => {
                if let update::State::Newer(version) = &self.update {
                    if let Err(e) = open::that_detached(update::page(version)) {
                        self.say(trf!("Não foi possível abrir o navegador: {e}", "Could not open the browser: {e}"));
                    }
                }
            }
            Action::Theme => {
                self.settings.dark = !self.settings.dark;
                theme::apply(ctx, self.settings.dark);
                self.save_soon();
            }
        }
    }

    /// Runs a file dialog without freezing the terminals.
    pub(crate) fn pick(
        &self,
        ctx: &egui::Context,
        work: impl std::future::Future<Output = Option<Message>> + Send + 'static,
    ) {
        let (inbox, ctx) = (self.inbox.clone(), ctx.clone());
        self.runtime.spawn(async move {
            if let Some(message) = work.await {
                inbox.send(message).ok();
                ctx.request_repaint();
            }
        });
    }

    fn quick_connect(&mut self, ctx: &egui::Context) {
        let text = self.quick.trim().to_owned();
        if text.is_empty() {
            return;
        }
        // A saved connection's name wins over an address.
        let all = self.vault.iter().flat_map(|v| &v.data.bookmarks).chain(&self.company.servers);
        let saved = all.into_iter().find(|b| b.title().eq_ignore_ascii_case(&text)).cloned();
        match saved.or_else(|| parse_address(&text)) {
            Some(b) => {
                self.quick.clear();
                self.connect(ctx, b);
            }
            None => self.say(tr!(
                "Digite o endereço assim: usuário@servidor ou usuário@servidor:porta.",
                "Type the address like this: user@server or user@server:port."
            )),
        }
    }

    // ---- drawing ----

    fn ribbon(&mut self, ui: &mut Ui) {
        let mut act = None;
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            if ribbon_button(ui, icon::PLUGS_CONNECTED, tr!("Nova sessão", "New session"), BLUE, false, tr!("Criar uma conexão (Ctrl+Shift+N)", "Create a connection (Ctrl+Shift+N)")).clicked() {
                act = Some(Action::NewSession);
            }
            let on = self.side == Some(Side::Sessions);
            if ribbon_button(ui, icon::BOOKMARKS, tr!("Sessões", "Sessions"), YELLOW, on, tr!("Mostrar as conexões salvas", "Show the saved connections")).clicked() {
                act = Some(Action::Side(Side::Sessions));
            }
            let on = self.side == Some(Side::Files);
            if ribbon_button(ui, icon::FOLDER_OPEN, tr!("Arquivos", "Files"), YELLOW, on, tr!("Mostrar os arquivos do servidor", "Show the server's files")).clicked() {
                act = Some(Action::Side(Side::Files));
            }
            let on = self.company.session.is_some();
            if ribbon_button(ui, icon::VAULT, "Vault", PURPLE, on, tr!("Servidores do Vault da empresa (HashiCorp)", "Servers from the company's Vault (HashiCorp)")).clicked() {
                act = Some(Action::Company);
            }
            ui.separator();
            let split = ribbon_button(ui, icon::SQUARES_FOUR, tr!("Dividir", "Split"), GREEN, self.layout != Layout::Single, tr!("Ver várias conexões ao mesmo tempo", "See several connections at once"));
            egui::Popup::menu(&split).show(|ui| {
                for (layout, icon, label, keys) in [
                    (Layout::Single, icon::SQUARE, tr!("Um terminal", "One terminal"), "Ctrl+Alt+1"),
                    (Layout::Columns, icon::SQUARE_SPLIT_HORIZONTAL, tr!("Dois, lado a lado", "Two, side by side"), "Ctrl+Alt+2"),
                    (Layout::Rows, icon::SQUARE_SPLIT_VERTICAL, tr!("Dois, um sobre o outro", "Two, one above the other"), "Ctrl+Alt+3"),
                    (Layout::Four, icon::GRID_FOUR, tr!("Quatro terminais", "Four terminals"), "Ctrl+Alt+4"),
                ] {
                    let button = egui::Button::new(format!("{icon}  {label}"))
                        .shortcut_text(keys)
                        .selected(self.layout == layout);
                    if ui.add(button).clicked() {
                        act = Some(Action::Layout(layout));
                    }
                }
            });
            if ribbon_button(ui, icon::BROADCAST, "MultiCast", ACCENT, self.multi, tr!("Digitar em todos os terminais ao mesmo tempo", "Type in all terminals at once")).clicked() {
                act = Some(Action::Multi);
            }
            ui.separator();
            if ribbon_button(ui, icon::GEAR_SIX, tr!("Ajustes", "Settings"), BLUE, false, tr!("Ajustes do programa", "Program settings")).clicked() {
                act = Some(Action::Settings);
            }
            if ribbon_button(ui, icon::QUESTION, tr!("Ajuda", "Help"), PURPLE, false, tr!("Atalhos de teclado (Ctrl+Shift+H)", "Keyboard shortcuts (Ctrl+Shift+H)")).clicked() {
                act = Some(Action::Help);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ribbon_button(ui, icon::LOCK_KEY, tr!("Bloquear", "Lock"), RED, false, tr!("Fechar o cofre; as conexões continuam abertas", "Close the vault; connections stay open")).clicked() {
                    act = Some(Action::Lock);
                }
                let (i, label) = if self.settings.dark { (icon::SUN, tr!("Claro", "Light")) } else { (icon::MOON, tr!("Escuro", "Dark")) };
                if ribbon_button(ui, i, label, YELLOW, false, tr!("Trocar as cores do programa", "Change the program's colors")).clicked() {
                    act = Some(Action::Theme);
                }
                if let update::State::Newer(version) = &self.update {
                    let tip = trf!("Abrir a página para baixar a versão {version}", "Open the page to download version {version}");
                    if ribbon_button(ui, icon::DOWNLOAD_SIMPLE, tr!("Atualizar", "Update"), GREEN, true, &tip).clicked() {
                        act = Some(Action::GetUpdate);
                    }
                }
            });
        });
        self.actions.extend(act);
    }

    fn tab_row(&mut self, ui: &mut Ui) {
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 3.0;
            let hint = trf!("{}  Conectar: usuário@servidor", "{}  Connect: user@server", icon::MAGNIFYING_GLASS);
            // The original's quick-connect box is 241 wide.
            let edit = egui::TextEdit::singleline(&mut self.quick).hint_text(hint).desired_width(231.0);
            let response = ui.add(edit);
            if std::mem::take(&mut self.focus_quick) {
                response.request_focus();
            }
            if response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                self.actions.push(Action::QuickConnect);
            }
            egui::ScrollArea::horizontal().auto_shrink([false, true]).show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 3.0;
                    let active = self.active_id();
                    let ids: Vec<u64> = self.tabs.iter().map(|t| t.id).collect();
                    for id in ids {
                        self.tab_button(ui, id, active == Some(id));
                    }
                    if theme::icon_button(ui, icon::PLUS, None, tr!("Nova sessão", "New session")).clicked() {
                        self.actions.push(Action::NewSession);
                    }
                });
            });
        });
    }

    fn tab_button(&mut self, ui: &mut Ui, id: u64, active: bool) {
        let shown = self.panes[..self.layout.panes()].contains(&Some(id));
        let members = self.tabs.iter().filter(|t| t.in_multi).count();
        let in_multi = self.multi;
        let count = self.tabs.len();
        let Some(index) = self.tabs.iter().position(|t| t.id == id) else { return };
        let tab = &mut self.tabs[index];
        if shown {
            tab.seen = true;
        }
        let (_, rect) = ui.allocate_space(egui::vec2(168.0, 24.0));
        // An id that goes along when the tab changes places.
        let response = ui.interact(rect, Id::unique(("tab", id)), egui::Sense::click_and_drag());
        let dragged = response.dragged_by(egui::PointerButton::Primary);
        if dragged {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
            // It takes the place under the pointer.
            if let Some(at) = response.interact_pointer_pos() {
                let gap = ui.spacing().item_spacing.x;
                let by = ((at.x - rect.left() + gap / 2.0) / (rect.width() + gap)).floor();
                let to = (index as f32 + by).clamp(0.0, count as f32 - 1.0) as usize;
                if to != index {
                    self.actions.push(Action::MoveTab(id, to));
                }
            }
            ui.scroll_to_rect(rect, None);
        }
        response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, active, tab.title()));
        let visuals = ui.visuals();
        let fill = if active {
            visuals.extreme_bg_color
        } else if response.hovered() || dragged {
            visuals.widgets.hovered.weak_bg_fill
        } else {
            visuals.faint_bg_color
        };
        let corners = egui::CornerRadius { nw: 5, ne: 5, sw: 0, se: 0 };
        ui.painter().rect_filled(rect, corners, fill);
        if let Some(color) = tab.color {
            ui.painter().rect_filled(rect, corners, color.gamma_multiply(if active { 0.6 } else { 0.35 }));
        }
        if dragged {
            ui.painter().rect_stroke(rect, corners, egui::Stroke::new(1.0, ACCENT), egui::StrokeKind::Inside);
        }
        if active {
            let line = Rect::from_min_size(rect.min, egui::vec2(rect.width(), 2.0));
            ui.painter().rect_filled(line, 1.0, ACCENT);
        }
        let (mark, color) = match &tab.state {
            State::Connecting(_) => (icon::CIRCLE_NOTCH, YELLOW),
            State::Connected => (icon::TERMINAL_WINDOW, GREEN),
            State::Ended(_) => (icon::PLUGS, RED),
        };
        let left = rect.left_center() + egui::vec2(8.0, 0.0);
        if tab.color.is_some() {
            // The state stays readable over any color.
            let back = Rect::from_center_size(left + egui::vec2(7.5, 0.0), egui::vec2(20.0, 18.0));
            ui.painter().rect_filled(back, 4.0, ui.visuals().extreme_bg_color);
        }
        ui.painter().text(left, egui::Align2::LEFT_CENTER, mark, egui::FontId::proportional(15.0), color);
        let mut job = egui::text::LayoutJob::simple_singleline(
            tab.title(),
            egui::FontId::proportional(12.5),
            // Off the MultiCast screen in use.
            if in_multi && !tab.in_multi { weak(ui) } else { ui.visuals().text_color() },
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width() - 54.0);
        let galley = ui.painter().layout_job(job);
        let at = egui::pos2(rect.left() + 28.0, rect.center().y - galley.size().y / 2.0);
        ui.painter().galley(at, galley, ui.visuals().text_color());
        if !tab.seen && !active {
            ui.painter().circle_filled(rect.right_top() + egui::vec2(-6.0, 6.0), 3.0, RED);
        }

        let close_rect = Rect::from_center_size(rect.right_center() - egui::vec2(13.0, 0.0), egui::vec2(18.0, 18.0));
        let close = ui.interact(close_rect, Id::unique(("close-tab", id)), egui::Sense::click());
        close.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tr!("Fechar aba", "Close tab")));
        if close.hovered() {
            ui.painter().rect_filled(close_rect, 4.0, RED.gamma_multiply(0.6));
        }
        if close.hovered() || response.hovered() || active {
            let font = egui::FontId::proportional(12.0);
            ui.painter().text(close_rect.center(), egui::Align2::CENTER_CENTER, icon::X, font, ui.visuals().text_color());
        }
        // The address, and the title the server's program gave its terminal.
        let program = tab.terminal.lock().unwrap().outbox.lock().unwrap().title.clone();
        let address = [Some(tab.bookmark.address()), program].into_iter().flatten().collect::<Vec<_>>().join("\n");
        let saved = tab.bookmark.id != 0;
        let member = tab.in_multi;
        let color = tab.color;
        if close.clicked() || response.middle_clicked() {
            self.actions.push(Action::Close(id));
        } else if response.clicked() {
            self.actions.push(Action::Select(id));
        }
        if response.double_clicked() {
            self.actions.push(Action::RenameTab(id));
        }
        let actions = &mut self.actions;
        response.context_menu(|ui| {
            let mut item = |label: &str, action: Action| {
                if ui.button(label).clicked() {
                    actions.push(action);
                }
            };
            item(tr!("Reconectar", "Reconnect"), Action::Reconnect(id));
            item(tr!("Duplicar", "Duplicate"), Action::Duplicate(id));
            item(tr!("Mudar o nome da aba…", "Rename the tab…"), Action::RenameTab(id));
            if !saved {
                item(tr!("Salvar no cofre…", "Save to vault…"), Action::SaveTab(id));
            }
            if !member {
                item(tr!("Adicionar ao MultiCast", "Add to MultiCast"), Action::MultiMember(id, true));
            } else if members > 1 {
                item(tr!("Remover do MultiCast", "Remove from MultiCast"), Action::MultiMember(id, false));
            }
            item(tr!("Fechar", "Close"), Action::Close(id));
            item(tr!("Fechar as outras", "Close the others"), Action::CloseOthers(id));
            ui.separator();
            ui.menu_button(tr!("Cor da aba", "Tab color"), |ui| {
                for (c, name) in theme::tab_colors() {
                    let r = ui.add(egui::Button::new(format!("       {name}")).selected(color == Some(c)));
                    let sample = Rect::from_center_size(r.rect.left_center() + egui::vec2(13.0, 0.0), egui::vec2(12.0, 12.0));
                    ui.painter().rect_filled(sample, 3.0, c);
                    if r.clicked() {
                        actions.push(Action::ColorTab(id, Some(c)));
                    }
                }
                ui.separator();
                if ui.add_enabled(color.is_some(), egui::Button::new(tr!("Sem cor", "No color"))).clicked() {
                    actions.push(Action::ColorTab(id, None));
                }
            });
        });
        response.on_hover_text(address);
    }

    fn status_bar(&mut self, ui: &mut Ui) {
        ui.horizontal_centered(|ui| {
            let (mark, color, text) = match self.active_tab() {
                _ if self.vault.is_none() => (icon::LOCK_KEY, RED, tr!("Cofre bloqueado", "Vault locked").to_owned()),
                None => (icon::CIRCLE, weak(ui), tr!("Nenhuma conexão aberta", "No open connection").to_owned()),
                Some(t) => match &t.state {
                    State::Connecting(s) => (icon::CIRCLE_NOTCH, YELLOW, s.clone()),
                    State::Connected if t.bookmark.kind != Kind::Ssh => (icon::CHECK_CIRCLE, GREEN, t.bookmark.address()),
                    State::Connected => {
                        let address = t.bookmark.address();
                        let text = match t.kex.as_deref() {
                            Some(kex) if crate::ssh::post_quantum(kex) => {
                                trf!("Conectado a {address} · pós-quântico ({kex})", "Connected to {address} · post-quantum ({kex})")
                            }
                            Some(kex) => trf!(
                                "Conectado a {address} · sem pós-quântico: o servidor não oferece ({kex})",
                                "Connected to {address} · not post-quantum: the server doesn't offer it ({kex})"
                            ),
                            None => trf!("Conectado a {address}", "Connected to {address}"),
                        };
                        (icon::CHECK_CIRCLE, GREEN, text)
                    }
                    State::Ended(Some(why)) => (icon::WARNING, RED, why.clone()),
                    State::Ended(None) => (icon::PLUGS, RED, tr!("Conexão encerrada", "Connection closed").to_owned()),
                },
            };
            ui.label(RichText::new(mark).color(color).size(14.0));
            ui.add(egui::Label::new(RichText::new(text).size(12.0)).truncate());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let transfers: usize =
                    self.tabs.iter().map(|t| t.files.transfers.iter().filter(|t| t.active()).count()).sum();
                if transfers > 0 {
                    let s = if transfers == 1 {
                        tr!("transferência", "transfer")
                    } else {
                        tr!("transferências", "transfers")
                    };
                    ui.label(RichText::new(format!("{} {transfers} {s}", icon::ARROWS_DOWN_UP)).size(12.0));
                }
                if let Some(t) = self.active_tab().filter(|_| self.vault.is_some()) {
                    let (c, r) = t.terminal.lock().unwrap().size();
                    ui.label(RichText::new(format!("{c}×{r}")).size(12.0).color(weak(ui)));
                }
            });
        });
    }

    /// The card that creates or opens the vault. Nothing else works until it's open.
    fn gate(&mut self, ui: &mut Ui) {
        let from = self.gate.import.clone();
        let new = from.is_none() && !self.vault_path.exists();
        ui.vertical_centered(|ui| {
            ui.add_space((ui.available_height() * 0.5 - 210.0).max(16.0));
            egui::Frame::new()
                .fill(ui.visuals().window_fill)
                .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
                .corner_radius(10.0)
                .inner_margin(26.0)
                .show(ui, |ui| {
                    ui.set_width(350.0);
                    ui.label(RichText::new(if new { icon::VAULT } else { icon::LOCK_KEY }).size(46.0).color(ACCENT));
                    let heading = if from.is_some() {
                        tr!("Importe o seu cofre", "Import your vault")
                    } else if new {
                        tr!("Crie o seu cofre", "Create your vault")
                    } else {
                        tr!("Abra o seu cofre", "Open your vault")
                    };
                    ui.heading(heading);
                    let text = if from.is_some() {
                        tr!(
                            "Digite a senha mestra do cofre escolhido. Ele passa a ser o deste computador, com a mesma senha.",
                            "Type the master password of the chosen vault. It becomes this computer's vault, with the same password."
                        )
                    } else if new {
                        tr!(
                            "O cofre guarda, criptografados neste computador, os servidores, usuários, senhas e chaves. \
                             Escolha a senha mestra que o abre.",
                            "The vault keeps servers, users, passwords and keys encrypted on this computer. \
                             Choose the master password that opens it."
                        )
                    } else if self.tabs.is_empty() {
                        tr!("Digite a senha mestra para ver as suas conexões.", "Type the master password to see your connections.")
                    } else {
                        tr!(
                            "As suas conexões continuam abertas. Digite a senha mestra para voltar a elas.",
                            "Your connections are still open. Type the master password to get back to them."
                        )
                    };
                    ui.label(RichText::new(text).color(weak(ui)));
                    if let Some(from) = &from {
                        ui.add(egui::Label::new(RichText::new(from.display().to_string()).small()).truncate());
                    }
                    ui.add_space(10.0);
                    let field = |ui: &mut Ui, value: &mut String, hint: &str| {
                        let edit = egui::TextEdit::singleline(value)
                            .password(true)
                            .hint_text(hint)
                            .margin(egui::Margin::symmetric(8, 6))
                            .desired_width(330.0);
                        ui.add(edit)
                    };
                    let first = field(ui, &mut self.gate.password, tr!("Senha mestra", "Master password"));
                    let mut enter = first.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                    let mut again = None;
                    if new {
                        let strength = vault::password_strength(&self.gate.password);
                        let color = if !vault::password_ok(&self.gate.password) {
                            RED
                        } else if strength < 1.0 {
                            YELLOW
                        } else {
                            GREEN
                        };
                        ui.add(egui::ProgressBar::new(strength).desired_width(330.0).desired_height(5.0).fill(color));
                        let second = field(ui, &mut self.gate.again, tr!("Repita a senha mestra", "Repeat the master password"));
                        if enter {
                            second.request_focus();
                        }
                        enter = second.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                        again = Some(second);
                        let rule = tr!(
                            "Pelo menos 8 caracteres, misturando 3 destes: minúsculas, maiúsculas, números e símbolos. \
                             Não há como recuperar esta senha se você a esquecer.",
                            "At least 8 characters, mixing 3 of these: lowercase, uppercase, numbers and symbols. \
                             There is no way to recover this password if you forget it."
                        );
                        ui.label(RichText::new(rule).small().color(weak(ui)));
                    }
                    let typing = first.has_focus() || again.is_some_and(|r| r.has_focus());
                    if !typing && !enter && ui.memory(|m| m.focused().is_none()) {
                        first.request_focus();
                    }
                    if !self.gate.error.is_empty() {
                        ui.label(RichText::new(&self.gate.error).color(RED));
                    }
                    ui.add_space(6.0);
                    let label = if from.is_some() {
                        tr!("Importar", "Import")
                    } else if new {
                        tr!("Criar cofre", "Create vault")
                    } else {
                        tr!("Abrir", "Open")
                    };
                    if theme::primary(ui, label, true).clicked() || enter {
                        self.open_gate(ui.ctx(), new);
                    } else if from.is_some() {
                        if ui.link(tr!("Voltar", "Back")).clicked() {
                            self.gate = Gate::default();
                        }
                    } else if new && ui.link(tr!("Já tenho um cofre: importar o arquivo…", "I already have a vault: import the file…")).clicked() {
                        self.pick_vault(ui.ctx());
                    }
                });
        });
    }

    fn open_gate(&mut self, ctx: &egui::Context, new: bool) {
        let g = &self.gate;
        let result = if let Some(from) = &g.import {
            Vault::adopt(from, &self.vault_path, &g.password).map_err(|e| match e {
                VaultError::WrongPassword => tr!("Essa senha não abre o cofre escolhido.", "This password does not open the chosen vault.").to_owned(),
                e => e.to_string(),
            })
        } else if new && !vault::password_ok(&g.password) {
            Err(tr!("Essa senha ainda é fraca. Veja a regra acima.", "This password is still weak. See the rule above.").to_owned())
        } else if new && g.password != g.again {
            Err(tr!("As duas senhas não são iguais.", "The two passwords do not match.").to_owned())
        } else if new {
            Vault::create(&self.vault_path, &g.password).map_err(|e| e.to_string())
        } else {
            Vault::open(&self.vault_path, &g.password).map_err(|e| e.to_string())
        };
        match result {
            Ok(v) => self.unlock(ctx, v),
            Err(e) => {
                self.gate.error = e;
                if !new {
                    self.gate.password.clear();
                }
            }
        }
    }

    fn center(&mut self, ui: &mut Ui) {
        let full = ui.max_rect();
        if self.multi {
            return self.multi_grid(ui, full);
        }
        let rects = self.pane_rects(ui, full);
        let split = rects.len() > 1;
        for (pane, rect) in rects.into_iter().enumerate() {
            let tab = self.panes[pane].filter(|id| self.tab(*id).is_some());
            let mut body = rect;
            if split {
                let head = Rect::from_min_size(rect.min, egui::vec2(rect.width(), 22.0));
                body.min.y = head.max.y;
                self.pane_head(ui, head, pane, tab);
            }
            match tab {
                Some(id) => self.terminal(ui, body, id, pane == self.active),
                None => {
                    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(body.shrink(14.0)).id_salt(("picker", pane)));
                    child.set_clip_rect(body);
                    self.picker(&mut child, pane, split);
                }
            }
        }
        if self.find.is_some() {
            self.find_bar(ui, full);
        }
    }

    fn pane_rects(&mut self, ui: &mut Ui, full: Rect) -> Vec<Rect> {
        let columns = matches!(self.layout, Layout::Columns | Layout::Four);
        let rows = matches!(self.layout, Layout::Rows | Layout::Four);
        let x = full.left() + (full.width() * self.split.x).round();
        let y = full.top() + (full.height() * self.split.y).round();
        let half = SPLITTER / 2.0;
        let bar_color = ui.visuals().panel_fill;
        if columns {
            let bar = Rect::from_x_y_ranges(x - half..=x + half, full.y_range());
            ui.painter().rect_filled(bar, 0.0, bar_color);
            let r = ui.interact(bar.expand2(egui::vec2(2.0, 0.0)), Id::unique("split-x"), egui::Sense::drag());
            if r.hovered() || r.dragged() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                ui.painter().rect_filled(bar, 0.0, ACCENT);
            }
            self.split.x = (self.split.x + r.drag_delta().x / full.width().max(1.0)).clamp(0.12, 0.88);
        }
        if rows {
            let bar = Rect::from_x_y_ranges(full.x_range(), y - half..=y + half);
            ui.painter().rect_filled(bar, 0.0, bar_color);
            let r = ui.interact(bar.expand2(egui::vec2(0.0, 2.0)), Id::unique("split-y"), egui::Sense::drag());
            if r.hovered() || r.dragged() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
                ui.painter().rect_filled(bar, 0.0, ACCENT);
            }
            self.split.y = (self.split.y + r.drag_delta().y / full.height().max(1.0)).clamp(0.12, 0.88);
        }
        let (l, r, t, b) = (full.left(), full.right(), full.top(), full.bottom());
        let rect = |x0: f32, x1: f32, y0: f32, y1: f32| Rect::from_min_max(egui::pos2(x0, y0), egui::pos2(x1, y1));
        match self.layout {
            Layout::Single => vec![full],
            Layout::Columns => vec![rect(l, x - half, t, b), rect(x + half, r, t, b)],
            Layout::Rows => vec![rect(l, r, t, y - half), rect(l, r, y + half, b)],
            Layout::Four => vec![
                rect(l, x - half, t, y - half),
                rect(x + half, r, t, y - half),
                rect(l, x - half, y + half, b),
                rect(x + half, r, y + half, b),
            ],
        }
    }

    fn pane_head(&mut self, ui: &mut Ui, rect: Rect, pane: usize, tab: Option<u64>) {
        let active = pane == self.active;
        let fill = if active { ACCENT.gamma_multiply(0.55) } else { ui.visuals().faint_bg_color };
        ui.painter().rect_filled(rect, 0.0, ui.visuals().panel_fill);
        ui.painter().rect_filled(rect, 0.0, fill);
        let title = tab.and_then(|id| self.tab(id)).map(|t| t.title()).unwrap_or_else(|| tr!("Vazio", "Empty").into());
        let at = rect.left_center() + egui::vec2(8.0, 0.0);
        let painter = ui.painter_at(rect.with_max_x(rect.right() - 26.0));
        let font = egui::FontId::proportional(12.0);
        painter.text(at, egui::Align2::LEFT_CENTER, title, font, ui.visuals().text_color());
        color_strip(ui, rect, tab.and_then(|id| self.tab(id)).and_then(|t| t.color));
        let click = ui.interact(rect.with_max_x(rect.right() - 26.0), Id::unique(("pane-head", pane)), egui::Sense::click());
        if click.clicked() {
            self.active = pane;
            self.focus_terminal = true;
        }
        if tab.is_some() {
            let tip = tr!("Tirar deste quadro (a conexão continua aberta)", "Remove from this pane (the connection stays open)");
            if out_button(ui, rect, ("pane-out", pane), tip) {
                self.panes[pane] = None;
                self.active = pane;
            }
        }
    }

    fn multi_grid(&mut self, ui: &mut Ui, full: Rect) {
        let head = Rect::from_min_size(full.min, egui::vec2(full.width(), 34.0));
        ui.painter().rect_filled(head, 0.0, ui.visuals().panel_fill);
        ui.painter().rect_filled(head, 0.0, ACCENT.gamma_multiply(0.45));
        let mut bar = ui.new_child(egui::UiBuilder::new().max_rect(head.shrink2(egui::vec2(10.0, 3.0))).id_salt("multi-bar"));
        bar.horizontal_centered(|ui| {
            ui.label(RichText::new(icon::BROADCAST).size(17.0));
            // With the Add button there is less room for the sentence.
            let room = if self.tabs.iter().all(|t| t.in_multi) { 700.0 } else { 850.0 };
            let narrow = ui.available_width() < room;
            let text = if narrow {
                "MultiCast"
            } else {
                tr!(
                    "MultiCast: o que você digitar vai para todos os terminais marcados.",
                    "MultiCast: what you type goes to all checked terminals."
                )
            };
            ui.label(RichText::new(text).strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button(tr!("Sair do MultiCast", "Leave MultiCast")).clicked() {
                    self.actions.push(Action::Multi);
                }
                ui.menu_button(trf!("Seleção {}", "Selection {}", icon::CARET_DOWN), |ui| {
                    if ui.button(tr!("Marcar todos", "Check all")).clicked() {
                        self.actions.push(Action::MultiAll(true));
                    }
                    if ui.button(tr!("Desmarcar todos", "Uncheck all")).clicked() {
                        self.actions.push(Action::MultiAll(false));
                    }
                    if ui.button(tr!("Inverter a seleção", "Invert the selection")).clicked() {
                        self.actions.push(Action::MultiInvert);
                    }
                    ui.checkbox(&mut self.sync_scroll, tr!("Rolar todos juntos", "Scroll all together"));
                });
                let out: Vec<_> = self.tabs.iter().filter(|t| !t.in_multi).map(|t| (t.id, t.title())).collect();
                if !out.is_empty() {
                    ui.menu_button(trf!("Adicionar ({}) {}", "Add ({}) {}", out.len(), icon::CARET_DOWN), |ui| {
                        for (id, title) in &out {
                            if ui.button(title).clicked() {
                                self.actions.push(Action::MultiMember(*id, true));
                            }
                        }
                        if out.len() > 1 {
                            ui.separator();
                            if ui.button(tr!("Adicionar todas", "Add all")).clicked() {
                                self.actions.extend(out.iter().map(|(id, _)| Action::MultiMember(*id, true)));
                            }
                        }
                    });
                }
            });
        });

        // The original's grid: two columns, as many rows as needed. One alone takes it all.
        let ids: Vec<u64> = self.tabs.iter().filter(|t| t.in_multi).map(|t| t.id).collect();
        let members = ids.len();
        let columns = members.min(2) as f32;
        let rows = ids.len().div_ceil(2);
        let area = full.with_min_y(head.max.y);
        ui.painter().rect_filled(area, 0.0, ui.visuals().panel_fill);
        let area = area.shrink(GRID_GAP / 2.0);
        let gaps = GRID_GAP * (rows as f32 - 1.0);
        let cell = egui::vec2((area.width() - GRID_GAP * (columns - 1.0)) / columns, (area.height() - gaps) / rows as f32);
        let active = self.active_id();
        for (i, id) in ids.into_iter().enumerate() {
            let at = egui::vec2((i % 2) as f32 * (cell.x + GRID_GAP), (i / 2) as f32 * (cell.y + GRID_GAP));
            let frame = Rect::from_min_size(area.min + at, cell);
            let rect = frame.shrink(GRID_LINE);
            let head = Rect::from_min_size(rect.min, egui::vec2(rect.width(), 24.0));
            let Some(tab) = self.tab_mut(id) else { continue };
            let fill = if tab.multi { ACCENT.gamma_multiply(0.3) } else { ui.visuals().faint_bg_color };
            ui.painter().rect_filled(head, 0.0, ui.visuals().panel_fill);
            ui.painter().rect_filled(head, 0.0, fill);
            color_strip(ui, head, tab.color);
            // A long name is cut short before the button.
            let place = Rect::from_min_max(head.min + egui::vec2(6.0, 0.0), head.max - egui::vec2(26.0, 0.0));
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(place).id_salt(("multi-head", id)));
            child.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
            let title = RichText::new(tab.title()).size(12.5);
            let changed = child.horizontal_centered(|ui| ui.checkbox(&mut tab.multi, title).changed()).inner;
            let tip = tr!("Remover do MultiCast (a conexão continua aberta)", "Remove from MultiCast (the connection stays open)");
            let remove = members > 1 && out_button(ui, head, ("multi-out", id), tip);
            self.focus_terminal |= changed;
            if remove {
                self.actions.push(Action::MultiMember(id, false));
            }
            self.terminal(ui, rect.with_min_y(head.max.y), id, active == Some(id));
            if self.tab(id).is_some_and(|t| !t.multi) {
                ui.painter().rect_filled(rect.with_min_y(head.max.y), 0.0, Color32::from_black_alpha(110));
            }
            let color = if active == Some(id) { ACCENT } else { Color32::from_gray(128) };
            ui.painter().rect_stroke(frame, 0.0, egui::Stroke::new(GRID_LINE, color), egui::StrokeKind::Inside);
        }
    }

    fn terminal(&mut self, ui: &mut Ui, rect: Rect, id: u64, active: bool) {
        let widget = terminal_id(id);
        let blocked = !self.dialogs.is_empty();
        if active && !blocked {
            // Typing goes to the terminal unless something else asked for the keyboard.
            let nobody = ui.memory(|m| m.focused().is_none());
            if std::mem::take(&mut self.focus_terminal) || nobody {
                ui.memory_mut(|m| m.request_focus(widget));
            }
        }
        let focused = active && ui.memory(|m| m.has_focus(widget));
        let Some(tab) = self.tab(id) else { return };
        let options = ViewOptions {
            font_size: self.settings.font_size,
            copy_on_select: self.settings.copy_on_select,
            // In MultiCast every included terminal shows a live cursor.
            focused: if self.multi { tab.casts() && self.was_focused } else { focused },
        };
        let out = term::view(ui, rect, widget, &tab.terminal, &options);
        if let Some((cols, rows)) = out.resized {
            tab.send(Command::Resize(cols, rows));
        }
        if !out.send.is_empty() && tab.connected() {
            tab.send(Command::Input(out.send));
        }
        if let State::Connecting(text) = &tab.state {
            let text = text.clone();
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink(20.0)).id_salt(("connecting", id)));
            child.horizontal(|ui| {
                ui.add(egui::Spinner::new().color(ACCENT));
                ui.label(RichText::new(text).color(term::FOREGROUND));
            });
        }
        if focused {
            let filter = EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: true };
            ui.memory_mut(|m| m.set_focus_lock_filter(widget, filter));
            ui.output_mut(|o| {
                o.ime = Some(egui::output::IMEOutput {
                    purpose: egui::IMEPurpose::Normal,
                    rect,
                    cursor_rect: out.cursor,
                    should_interrupt_composition: false,
                })
            });
            self.terminal_focused = true;
        }
        if out.clicked {
            self.select(id);
            ui.memory_mut(|m| m.request_focus(widget));
        }
        if let Some(text) = out.copy {
            ui.ctx().copy_text(text);
        }
        if out.paste_clicked && self.settings.right_click_paste {
            self.select(id);
            self.actions.push(Action::Paste);
        }
        if out.zoom != 0.0 {
            self.actions.push(Action::Zoom(out.zoom.signum()));
        }
        if out.scrolled != 0 && self.multi && self.sync_scroll {
            for t in self.tabs.iter().filter(|t| t.id != id && t.casts()) {
                t.terminal.lock().unwrap().scroll_lines(out.scrolled);
            }
        }
    }

    fn find_bar(&mut self, ui: &mut Ui, full: Rect) {
        let Some(mut find) = self.find.take() else { return };
        let rect = Rect::from_min_size(full.right_top() + egui::vec2(-346.0, 8.0), egui::vec2(330.0, 38.0));
        ui.painter().rect(rect, 6.0, ui.visuals().window_fill, ui.visuals().widgets.noninteractive.bg_stroke, egui::StrokeKind::Inside);
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink(7.0)).id_salt("find"));
        let mut keep = true;
        child.horizontal_centered(|ui| {
            let color = if find.missing { RED } else { ui.visuals().text_color() };
            let edit = egui::TextEdit::singleline(&mut find.text)
                .hint_text(tr!("Procurar no terminal", "Find in terminal"))
                .text_color(color)
                .desired_width(210.0);
            let r = ui.add(edit);
            if std::mem::take(&mut find.fresh) {
                r.request_focus();
            }
            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            let escape = ui.input(|i| i.key_pressed(Key::Escape));
            let up = theme::icon_button(ui, icon::CARET_UP, None, tr!("Anterior", "Previous")).clicked();
            let down = theme::icon_button(ui, icon::CARET_DOWN, None, tr!("Próxima", "Next")).clicked();
            if (enter || up || down) && !find.text.is_empty() {
                if let Some(t) = self.active_tab() {
                    find.missing = !t.terminal.lock().unwrap().find(&find.text, !down);
                }
                r.request_focus();
            } else if r.changed() {
                find.missing = false;
            }
            if theme::icon_button(ui, icon::X, None, tr!("Fechar a busca", "Close the search")).clicked() || escape {
                keep = false;
                self.focus_terminal = true;
            }
        });
        if keep {
            self.find = Some(find);
        }
    }

    fn show_toast(&mut self, ctx: &egui::Context) {
        let Some((text, since)) = &self.toast else { return };
        let left = Duration::from_secs(7).saturating_sub(since.elapsed());
        if left.is_zero() {
            self.toast = None;
            return;
        }
        ctx.request_repaint_after(left);
        let clicked = egui::Area::new(Id::unique("toast"))
            .anchor(egui::Align2::CENTER_BOTTOM, egui::vec2(0.0, -36.0))
            .order(egui::Order::Tooltip)
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style()).inner_margin(12.0).show(ui, |ui| {
                    ui.set_max_width(520.0);
                    ui.add(egui::Label::new(format!("{}  {text}", icon::INFO)).sense(egui::Sense::click())).clicked()
                })
                .inner
            })
            .inner;
        if clicked {
            self.toast = None;
        }
    }

    fn screenshot(&mut self, ctx: &egui::Context) {
        use std::sync::atomic::Ordering;
        let Some(shot) = &mut self.shot else { return };
        shot.frame += 1;
        ctx.request_repaint();
        if shot.done.load(Ordering::Acquire) {
            self.leaving = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        } else if shot.frame == 120 {
            let (path, done) = (shot.path.clone(), shot.done.clone());
            ctx.request_screenshot(move |picture| {
                if let Err(e) = save_png(&path, &picture) {
                    eprintln!("screenshot: {e}");
                    std::process::exit(1);
                }
                done.store(true, Ordering::Release);
            });
        }
    }

    fn timers(&mut self, ctx: &egui::Context) {
        if let Some(at) = self.save_at {
            let left = at.saturating_duration_since(Instant::now());
            if left.is_zero() {
                self.save_vault();
            } else {
                ctx.request_repaint_after(left);
            }
        }
        if ctx.input(|i| !i.events.is_empty() || i.pointer.is_moving()) {
            self.last_input = Instant::now();
        }
        if self.settings.lock_minutes > 0 && self.vault.is_some() {
            let limit = Duration::from_secs(self.settings.lock_minutes as u64 * 60);
            let left = limit.saturating_sub(self.last_input.elapsed());
            if left.is_zero() {
                self.lock();
            } else {
                ctx.request_repaint_after(left);
            }
        }
        if ctx.input(|i| i.viewport().close_requested()) && !self.leaving {
            let open = self.tabs.iter().filter(|t| t.connected()).count();
            if open > 0 {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                if !self.dialogs.iter().any(|d| matches!(d, Dialog::Leave(_))) {
                    self.dialogs.push_front(Dialog::Leave(open));
                    self.dialog_fresh = true;
                }
            }
        }
    }

    pub(crate) fn leave(&mut self, ctx: &egui::Context) {
        self.leaving = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    fn dropped_files(&mut self, ctx: &egui::Context) {
        let files: Vec<PathBuf> =
            ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_owned()).collect());
        if files.is_empty() || self.vault.is_none() || !self.dialogs.is_empty() {
            return;
        }
        match self.active_id() {
            Some(id) => self.upload(id, files),
            None => self.say(tr!("Abra uma conexão antes de soltar arquivos aqui.", "Open a connection before dropping files here.")),
        }
    }
}

impl eframe::App for App {
    /// The window library's own copy and paste are off so Ctrl+C reaches the terminal; for every
    /// other field they are put back here.
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        #[cfg(feature = "devtools")]
        if let Some(mut script) = self.script.take() {
            self.script_frame += 1;
            script(self, ctx, raw, self.script_frame);
            self.script.get_or_insert(script);
        }
        let _ = ctx;
        if self.terminal_focused {
            return;
        }
        let mut events = Vec::with_capacity(raw.events.len());
        for e in raw.events.drain(..) {
            let edit = match &e {
                UiEvent::Key { key, pressed: true, modifiers: m, .. } if !m.alt => match key {
                    Key::C if m.command => Some(UiEvent::Copy),
                    Key::X if m.command => Some(UiEvent::Cut),
                    Key::Insert if m.command => Some(UiEvent::Copy),
                    Key::V if m.command => self.read_clipboard().map(UiEvent::Paste),
                    Key::Insert if m.shift => self.read_clipboard().map(UiEvent::Paste),
                    _ => None,
                },
                _ => None,
            };
            events.push(edit.unwrap_or(e));
        }
        raw.events = events;
    }

    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.receive(&ctx);
        self.timers(&ctx);
        self.watch_edits(&ctx);
        self.dropped_files(&ctx);
        self.keyboard(&ctx);
        self.was_focused = std::mem::take(&mut self.terminal_focused);

        let open = self.vault.is_some();
        let bar = |ui: &Ui, m| egui::Frame::new().fill(ui.visuals().panel_fill).inner_margin(m);
        // Heights from the original: 56 for the toolbar, 28 for the tabs.
        egui::Panel::top("ribbon").exact_size(56.0).frame(bar(ui, egui::Margin::symmetric(6, 2))).show(ui, |ui| {
            if !open {
                ui.disable();
            }
            self.ribbon(ui);
        });
        egui::Panel::top("tabs").exact_size(30.0).frame(bar(ui, egui::Margin::symmetric(4, 2))).show(ui, |ui| {
            if !open {
                ui.disable();
            } else {
                self.tab_row(ui);
            }
        });
        egui::Panel::bottom("status").exact_size(24.0).frame(bar(ui, egui::Margin::symmetric(8, 2))).show(ui, |ui| {
            self.status_bar(ui);
        });
        if open {
            self.sidebar(ui);
        }
        let back = if open && self.active_tab().is_some() { term::BACKGROUND } else { ui.visuals().extreme_bg_color };
        egui::CentralPanel::default().frame(egui::Frame::new().fill(back)).show(ui, |ui| {
            if open {
                self.center(ui);
            } else {
                self.gate(ui);
            }
        });

        self.show_dialog(&ctx);
        self.watch_recording();
        for action in std::mem::take(&mut self.actions) {
            self.act(&ctx, action);
            ctx.request_repaint();
        }
        self.show_toast(&ctx);
        self.screenshot(&ctx);
    }

    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        if self.save_at.is_some() {
            self.save_vault();
        }
        self.tabs.clear();
        // Gives the Vault a moment to end the sign-in; closing never waits long for it.
        if let Some(session) = self.company.session.take() {
            let leave = company::off_thread(move || Ok(session.sign_out()));
            self.runtime.block_on(async { tokio::time::timeout(Duration::from_secs(2), leave).await.ok() });
        }
        // Copies opened for editing go away, unless one still has changes nobody sent.
        let unsent = self.edits.iter().any(|e| {
            std::fs::metadata(&e.local).and_then(|m| m.modified()).is_ok_and(|m| Some(m) != e.modified)
        });
        if let Some(dir) = self.edit_dir.take().filter(|_| !unsent) {
            std::fs::remove_dir_all(dir).ok();
        }
    }
}

/// At the right end of a terminal's heading, the same in a split and in MultiCast: takes it off the screen.
fn out_button(ui: &mut Ui, head: Rect, id: impl std::hash::Hash + std::fmt::Debug, tip: &str) -> bool {
    let place = Rect::from_center_size(head.right_center() - egui::vec2(13.0, 0.0), egui::vec2(20.0, 20.0));
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(place).id_salt(id));
    theme::icon_button(&mut child, icon::ARROW_LINE_UP, None, tip).clicked()
}

/// The tab's color, at the left end of its terminal's heading.
fn color_strip(ui: &Ui, head: Rect, color: Option<Color32>) {
    if let Some(color) = color {
        ui.painter().rect_filled(head.with_max_x(head.left() + 5.0), 0.0, color);
    }
}

/// These tabs (id, ended), when all of them ended. In MultiCast one that ended early waits for the
/// others: a command typed for them has the letters and spaces that would close or reconnect it.
fn all_ended(tabs: impl Iterator<Item = (u64, bool)>) -> Vec<u64> {
    tabs.map(|(id, ended)| ended.then_some(id)).collect::<Option<_>>().unwrap_or_default()
}

/// What a key does in the terminals whose sessions ended, as their closing words say.
fn ended_key(key: Key, m: Modifiers, tabs: &[u64]) -> Vec<Action> {
    if m.ctrl || m.alt || m.command {
        return Vec::new();
    }
    match key {
        Key::Enter | Key::Space => tabs.iter().map(|t| Action::Close(*t)).collect(),
        Key::R => tabs.iter().map(|t| Action::Reconnect(*t)).collect(),
        Key::S => vec![Action::SaveOutputs(tabs.to_vec())],
        _ => Vec::new(),
    }
}

/// The original's shortcuts, plus the usual terminal copy and paste.
fn shortcut(key: Key, m: Modifiers) -> Option<Action> {
    let ctrl = m.ctrl || m.mac_cmd;
    Some(match (ctrl, m.shift, m.alt, key) {
        (true, false, true, Key::T) => Action::NewSession,
        (true, true, false, Key::N) => Action::NewSession,
        (true, false, true, Key::Q) => Action::CloseActive,
        (true, false, true, Key::ArrowLeft) => Action::Step(-1),
        (true, false, true, Key::ArrowRight) => Action::Step(1),
        (true, false, false, Key::Tab) => Action::Step(1),
        (true, true, false, Key::Tab) => Action::Step(-1),
        (true, false, true, Key::Num1) => Action::Layout(Layout::Single),
        (true, false, true, Key::Num2) => Action::Layout(Layout::Columns),
        (true, false, true, Key::Num3) => Action::Layout(Layout::Rows),
        (true, false, true, Key::Num4) => Action::Layout(Layout::Four),
        (true, true, false, Key::B) => Action::Sidebar,
        (true, true, false, Key::S) => Action::SaveOutput,
        (true, true, false, Key::F) => Action::Find,
        (true, true, false, Key::Q) => Action::FocusQuick,
        (true, true, false, Key::U) => Action::DuplicateActive,
        (true, false, false, Key::F2) => Action::RenameActive,
        (true, true, false, Key::H) => Action::Help,
        (true, true, false, Key::C) | (true, false, false, Key::Insert) => Action::CopyText,
        (true, true, false, Key::V | Key::Insert) | (false, true, false, Key::Insert) => Action::Paste,
        (true, _, false, Key::Plus | Key::Equals) => Action::Zoom(1.0),
        (true, false, false, Key::Minus) => Action::Zoom(-1.0),
        (true, false, false, Key::Num0) => Action::Zoom(0.0),
        (false, false, false, Key::F11) => Action::Fullscreen,
        // On a Mac, Command does what people expect there.
        (_, false, false, Key::C) if m.mac_cmd => Action::CopyText,
        (_, false, false, Key::V) if m.mac_cmd => Action::Paste,
        _ => return None,
    })
}

/// What each shortcut does and its keys, in the language in use.
pub fn shortcuts() -> &'static [(&'static str, &'static str)] {
    if crate::i18n::is_en() { SHORTCUTS_EN } else { SHORTCUTS_PT }
}

const SHORTCUTS_PT: &[(&str, &str)] = &[
    ("Nova sessão", "Ctrl+Shift+N ou Ctrl+Alt+T"),
    ("Conexão rápida", "Ctrl+Shift+Q"),
    ("Fechar a aba", "Ctrl+Alt+Q"),
    ("Aba anterior / próxima", "Ctrl+Alt+← / →  ou Ctrl+Tab"),
    ("Um / dois / quatro terminais", "Ctrl+Alt+1, 2, 3, 4"),
    ("Mostrar ou esconder a lateral", "Ctrl+Shift+B"),
    ("Copiar / colar", "Ctrl+Shift+C / Shift+Insert"),
    ("Procurar no terminal", "Ctrl+Shift+F"),
    ("Salvar a saída do terminal", "Ctrl+Shift+S"),
    ("Duplicar a aba", "Ctrl+Shift+U"),
    ("Dar um nome à sessão", "Ctrl+F2"),
    ("Aumentar / diminuir a letra", "Ctrl + / Ctrl −"),
    ("Rolar uma página", "Shift+PageUp / PageDown"),
    ("Tela cheia", "F11"),
    ("Esta ajuda", "Ctrl+Shift+H"),
];

const SHORTCUTS_EN: &[(&str, &str)] = &[
    ("New session", "Ctrl+Shift+N or Ctrl+Alt+T"),
    ("Quick connect", "Ctrl+Shift+Q"),
    ("Close the tab", "Ctrl+Alt+Q"),
    ("Previous / next tab", "Ctrl+Alt+← / →  or Ctrl+Tab"),
    ("One / two / four terminals", "Ctrl+Alt+1, 2, 3, 4"),
    ("Show or hide the sidebar", "Ctrl+Shift+B"),
    ("Copy / paste", "Ctrl+Shift+C / Shift+Insert"),
    ("Find in terminal", "Ctrl+Shift+F"),
    ("Save the terminal output", "Ctrl+Shift+S"),
    ("Duplicate the tab", "Ctrl+Shift+U"),
    ("Name the session", "Ctrl+F2"),
    ("Bigger / smaller text", "Ctrl + / Ctrl −"),
    ("Scroll one page", "Shift+PageUp / PageDown"),
    ("Full screen", "F11"),
    ("This help", "Ctrl+Shift+H"),
];

fn private_dir(dir: &Path) -> std::io::Result<()> {
    #[allow(unused_mut)]
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(dir)
}

/// Opens a file that came from a server. Only harmless kinds go to their usual program; all
/// others open as plain text, so a downloaded script or program is never run by a double-click.
fn open_file(path: &Path) -> Result<(), String> {
    if opens_in_its_own_program(path) {
        return open::that_detached(path).map_err(|e| trf!("Não foi possível abrir o arquivo: {e}", "Could not open the file: {e}"));
    }
    let editors: &[(&str, &[&str])] = if cfg!(windows) {
        &[("notepad.exe", &[])]
    } else if cfg!(target_os = "macos") {
        &[("open", &["-t"])]
    } else {
        &[("gnome-text-editor", &[]), ("gedit", &[]), ("kate", &[]), ("kwrite", &[]), ("mousepad", &[]), ("xed", &[])]
    };
    let opened = editors.iter().any(|(program, args)| {
        std::process::Command::new(program).args(*args).arg(path).spawn().is_ok()
    });
    if opened { Ok(()) } else { Err(trf!(
            "Nenhum editor de texto encontrado. O arquivo está em {}",
            "No text editor found. The file is at {}",
            path.display()
        )) }
}

/// The kinds that can't carry a program. The old Office formats (doc, xls, ppt) can carry macros,
/// so they open as text like any other unknown kind.
fn opens_in_its_own_program(path: &Path) -> bool {
    const SAFE: &[&str] = &[
        "txt", "log", "md", "csv", "json", "xml", "yml", "yaml", "pdf", "png", "jpg", "jpeg", "gif", "bmp",
        "webp", "docx", "xlsx", "pptx", "odt", "ods", "odp", "mp3", "mp4", "wav",
    ];
    let extension = path.extension().unwrap_or_default().to_string_lossy().to_lowercase();
    SAFE.contains(&extension.as_str())
}

pub fn save_png(path: &Path, picture: &egui::ColorImage) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let bytes: Vec<u8> = picture.pixels().iter().flat_map(|p| [p.r(), p.g(), p.b(), 255]).collect();
    let [w, h] = picture.resolution();
    image::save_buffer(path, &bytes, w as u32, h as u32, image::ExtendedColorType::Rgba8).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_after_the_session_ended() {
        let press = |key| ended_key(key, Modifiers::NONE, &[7]);
        assert_eq!(press(Key::Enter), [Action::Close(7)]);
        assert_eq!(press(Key::Space), [Action::Close(7)]);
        assert_eq!(press(Key::R), [Action::Reconnect(7)]);
        assert_eq!(press(Key::S), [Action::SaveOutputs(vec![7])]);
        assert_eq!(ended_key(Key::S, Modifiers::SHIFT, &[7]), [Action::SaveOutputs(vec![7])]);
        assert_eq!(press(Key::A), []);
        assert_eq!(ended_key(Key::R, Modifiers::CTRL, &[7]), []);
    }

    #[test]
    fn keys_after_every_multicast_session_ended() {
        let press = |key| ended_key(key, Modifiers::NONE, &[7, 9]);
        assert_eq!(press(Key::Enter), [Action::Close(7), Action::Close(9)]);
        assert_eq!(press(Key::Space), press(Key::Enter));
        assert_eq!(press(Key::R), [Action::Reconnect(7), Action::Reconnect(9)]);
        assert_eq!(press(Key::S), [Action::SaveOutputs(vec![7, 9])]);

        assert_eq!(all_ended([(7, true), (9, true)].into_iter()), [7, 9]);
        assert!(all_ended([(7, true), (9, false)].into_iter()).is_empty(), "typing still goes to the other");
        assert!(all_ended(std::iter::empty()).is_empty());
    }

    #[test]
    fn terminal_keys_are_not_taken_by_the_program() {
        for key in [Key::C, Key::D, Key::Z, Key::Q, Key::W, Key::N, Key::T, Key::F, Key::V, Key::L] {
            assert_eq!(shortcut(key, Modifiers::CTRL), None, "Ctrl+{}", key.name());
        }
        let ctrl_shift = Modifiers::CTRL | Modifiers::SHIFT;
        assert_eq!(shortcut(Key::C, ctrl_shift), Some(Action::CopyText));
        assert_eq!(shortcut(Key::Num4, Modifiers::CTRL | Modifiers::ALT), Some(Action::Layout(Layout::Four)));
    }

    #[test]
    fn shortcut_list_follows_the_language() {
        use crate::i18n::{with_lang, Lang};
        assert_eq!(SHORTCUTS_PT.len(), SHORTCUTS_EN.len());
        for (pt, en) in SHORTCUTS_PT.iter().zip(SHORTCUTS_EN) {
            assert_eq!(pt.1.replace(" ou ", " or "), en.1, "the keys are the same in both");
        }
        let first = |lang| with_lang(lang, || shortcuts().first().copied());
        assert_eq!(first(Lang::Pt), Some(("Nova sessão", "Ctrl+Shift+N ou Ctrl+Alt+T")));
        assert_eq!(first(Lang::En), Some(("New session", "Ctrl+Shift+N or Ctrl+Alt+T")));
        assert_eq!(with_lang(Lang::En, || shortcuts()[1].0), "Quick connect");
    }

    #[test]
    fn files_that_could_carry_a_program_open_as_text() {
        for safe in ["notas.TXT", "foto.png", "planilha.xlsx", "texto.docx", "manual.pdf"] {
            assert!(opens_in_its_own_program(Path::new(safe)), "{safe}");
        }
        for risky in ["antigo.doc", "contas.XLS", "slides.ppt", "macro.docm", "script.sh", "programa.exe", "sem-tipo"] {
            assert!(!opens_in_its_own_program(Path::new(risky)), "{risky}");
        }
    }
}
