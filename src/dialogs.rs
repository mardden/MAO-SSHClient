//! Every question the program asks. One shows at a time; the others wait in line.

use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use eframe::egui::{self, Id, Key, RichText, TextEdit, Ui};
use egui_phosphor::regular as icon;

use crate::app::{shortcuts, Action, App};
use crate::company::{self, Method};
use crate::i18n::{self, Choice, Lang};
use crate::record;
use crate::session::Message;
use crate::sftp::{self, Conflict, Overwrite, RemotePath, SftpCommand};
use crate::ssh::{HostAnswer, HostQuestion, SecretQuestion};
use crate::term::Input;
use crate::update;
use crate::theme::{self, primary, secondary, weak, ACCENT, GREEN, RED, YELLOW};
use crate::vault::{self, AuthKind, Bookmark, Kind};

pub enum NameKind {
    Tab,
    /// A saved session, by its number in the vault.
    Saved(u64),
    Folder,
    File,
    Rename(RemotePath),
}

pub enum Dialog {
    Editor(Box<Editor>),
    Host(u64, HostQuestion),
    Secret(u64, SecretQuestion, Vec<String>),
    /// Tab, password, name for the session.
    SavePassword(u64, String, String),
    Conflict(u64, Conflict),
    Paste(String),
    Name(u64, NameKind, String),
    Delete(u64, Vec<RemotePath>),
    RemoveBookmark(u64),
    Edited(u64, RemotePath, PathBuf),
    CloseBusy(u64),
    Leave(usize),
    Settings(PasswordChange),
    Company(Box<CompanyForm>),
    Import(Import),
    Help,
    Licenses,
}

#[derive(Default)]
pub struct PasswordChange {
    current: String,
    new: String,
    again: String,
    result: Option<Result<(), String>>,
    /// The language picked on this computer, read once when Settings opens.
    language: Option<Choice>,
}

impl Dialog {
    /// The connection this question belongs to: closing it withdraws the question.
    pub fn tab(&self) -> Option<u64> {
        match self {
            Self::Host(t, _)
            | Self::Secret(t, ..)
            | Self::SavePassword(t, ..)
            | Self::Conflict(t, _)
            | Self::Name(t, ..)
            | Self::Delete(t, _)
            | Self::Edited(t, ..)
            | Self::CloseBusy(t) => Some(*t),
            _ => None,
        }
    }

    /// Questions from running connections wait behind the lock; everything else is dropped.
    pub fn survives_lock(&self) -> bool {
        matches!(self, Self::Host(..) | Self::Secret(..) | Self::Conflict(..) | Self::Edited(..))
    }

    /// The connection gave up waiting for this answer.
    fn stale(&self) -> bool {
        match self {
            Self::Host(_, q) => q.answer.is_closed(),
            Self::Secret(_, q, _) => q.answer.is_closed(),
            Self::Conflict(_, c) => c.answer.is_closed(),
            _ => false,
        }
    }
}

/// The form for a saved connection.
pub struct Editor {
    b: Bookmark,
    /// The open connection being saved, when the form came from its tab.
    from_tab: Option<u64>,
    port: String,
    error: String,
    show_password: bool,
    /// The Linux systems of the WSL, once asked for and once known.
    distros: Option<Arc<OnceLock<Vec<String>>>>,
}

impl Editor {
    pub fn new(b: Bookmark) -> Self {
        Self { port: b.port.to_string(), b, from_tab: None, error: String::new(), show_password: false, distros: None }
    }

    pub fn from_tab(tab: u64, b: Bookmark) -> Self {
        Self { from_tab: Some(tab), ..Self::new(b) }
    }

    pub fn set_key(&mut self, name: String, text: String) {
        use russh::keys::{decode_secret_key, Error};
        match decode_secret_key(&text, None) {
            Ok(_) | Err(Error::KeyIsEncrypted) => {
                (self.b.key_name, self.b.key_text) = (name, text);
                self.error.clear();
            }
            Err(_) if text.trim_start().starts_with("ssh-") || text.trim_start().starts_with("ecdsa-") => {
                self.error = tr!(
                    "Essa é a chave pública. Escolha o arquivo da chave privada (sem “.pub”).",
                    "That is the public key. Choose the private key file (without “.pub”)."
                )
                .into();
            }
            Err(e) => self.error = trf!("Esse arquivo não parece ser uma chave privada: {e}", "This file doesn't look like a private key: {e}"),
        }
    }

    fn check(&mut self) -> Result<Bookmark, String> {
        let mut b = self.b.clone();
        b.host = b.host.trim().to_owned();
        b.name = b.name.trim().to_owned();
        b.user = b.user.trim().to_owned();
        b.folder = b.folder.split('/').map(str::trim).filter(|s| !s.is_empty()).collect::<Vec<_>>().join("/");
        if b.kind != Kind::Ssh {
            if b.user.starts_with('-') || b.user.contains(char::is_whitespace) {
                return Err(tr!("O usuário não pode ter espaços nem começar com “-”.", "The user can't contain spaces or start with “-”.").into());
            }
            // Nothing of a server stays hidden in the vault after the type changes.
            let user = if b.kind == Kind::Wsl { b.user } else { String::new() };
            let distro = if b.kind == Kind::Wsl { b.distro } else { String::new() };
            let (command, remote_dir) = (b.command.trim().to_owned(), b.remote_dir.trim().to_owned());
            return Ok(Bookmark {
                id: b.id, kind: b.kind, name: b.name, folder: b.folder, notes: b.notes, port: 22, user, distro, command, remote_dir,
                ..Default::default()
            });
        }
        b.distro.clear();
        if b.host.is_empty() {
            return Err(tr!("Preencha o servidor: um nome ou endereço IP.", "Fill in the server: a name or IP address.").into());
        }
        if b.host.contains(char::is_whitespace) {
            return Err(tr!("O endereço do servidor não pode ter espaços.", "The server address can't contain spaces.").into());
        }
        b.port = self
            .port
            .trim()
            .parse::<u16>()
            .ok()
            .filter(|p| *p > 0)
            .ok_or(tr!("A porta é um número de 1 a 65535 (o normal é 22).", "The port is a number from 1 to 65535 (usually 22)."))?;
        if b.auth == AuthKind::Key && b.key_text.is_empty() {
            return Err(tr!("Escolha uma chave do cofre ou um arquivo de chave privada.", "Choose a key from the vault or a private key file.").into());
        }
        Ok(b)
    }
}

/// A vault file to join to this one.
pub struct Import {
    from: PathBuf,
    password: zeroize::Zeroizing<String>,
    replace: bool,
    error: String,
}

impl Import {
    pub fn new(from: PathBuf) -> Self {
        Self { from, password: Default::default(), replace: false, error: String::new() }
    }
}

/// Signing in to the company's Vault, and where it is.
pub struct CompanyForm {
    c: company::Config,
    secret: zeroize::Zeroizing<String>,
    error: String,
    /// Set up before: the administrator's part starts folded.
    known: bool,
}

impl CompanyForm {
    pub fn new(c: company::Config) -> Self {
        Self { known: c.ready(), c, secret: Default::default(), error: String::new() }
    }

    /// The video types a made-up address; the pretend Vault has another.
    #[cfg(feature = "devtools")]
    pub fn point_to(&mut self, address: &str) {
        self.c.address = address.to_owned();
    }

    pub fn set_ca(&mut self, text: String) {
        match company::check_ca(&text) {
            Ok(()) => {
                self.c.ca = text;
                self.error.clear();
            }
            Err(e) => self.error = e,
        }
    }
}

/// What a dialog wants after being drawn.
enum Then {
    Stay,
    Close,
}

fn title(ui: &mut Ui, mark: &str, color: egui::Color32, text: &str) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(mark).size(22.0).color(color));
        ui.heading(text);
    });
    ui.add_space(4.0);
}

/// Error texts start in lower case, to follow others; alone they are a sentence.
pub(crate) fn sentence(text: &str) -> String {
    let mut c = text.chars();
    let mut out: String = c.next().map(|f| f.to_uppercase().collect()).unwrap_or_default();
    out.push_str(c.as_str());
    if !out.ends_with(['.', '!', '?']) {
        out.push('.');
    }
    out
}

enum Folder {
    Pick,
    Show,
}

/// Buttons on the right, the main one last on the left of the group as each system expects.
fn buttons(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    ui.add_space(8.0);
    // One row high: with the rest of the height, a dialog could never get shorter again.
    let row = egui::vec2(ui.available_width(), 28.0);
    ui.allocate_ui_with_layout(row, egui::Layout::right_to_left(egui::Align::Center), add);
}

impl App {
    pub(crate) fn show_dialog(&mut self, ctx: &egui::Context) {
        while self.dialogs.front().is_some_and(Dialog::stale) {
            self.dialogs.pop_front();
            self.dialog_fresh = true;
        }
        if self.vault.is_none() && !matches!(self.dialogs.front(), Some(Dialog::Leave(_))) {
            return;
        }
        let Some(mut dialog) = self.dialogs.pop_front() else { return };
        if let Dialog::Host(_, q) = &mut dialog {
            // Another connection to the same server was accepted a moment ago.
            let known = self.vault.iter().flat_map(|v| &v.data.known_hosts);
            if known.into_iter().any(|k| k.host == q.host && k.port == q.port && k.key == q.key) {
                let (sender, _) = tokio::sync::oneshot::channel();
                std::mem::replace(&mut q.answer, sender).send(HostAnswer::Once).ok();
                self.dialog_fresh = true;
                ctx.request_repaint();
                return;
            }
        }
        let fresh = std::mem::take(&mut self.dialog_fresh);
        let frame = egui::Frame::popup(&ctx.global_style()).inner_margin(18.0).corner_radius(10.0);
        let shown = egui::Modal::new(Id::unique("dialog")).frame(frame).show(ctx, |ui| self.dialog(ui, &mut dialog, fresh));
        let escape = ctx.input(|i| i.key_pressed(Key::Escape)) && !shown.any_popup_open;
        match shown.inner {
            Then::Stay if !escape => self.dialogs.push_front(dialog),
            // Dropping an unanswered question answers "no".
            _ => {
                if matches!(dialog, Dialog::Company(_)) && self.company.busy && self.company.session.is_none() {
                    self.company_stop();
                }
                self.dialog_fresh = true;
                ctx.memory_mut(|m| {
                    if let Some(id) = m.focused() {
                        m.surrender_focus(id);
                    }
                });
                ctx.request_repaint();
            }
        }
    }

    fn dialog(&mut self, ui: &mut Ui, dialog: &mut Dialog, fresh: bool) -> Then {
        ui.set_width(430.0);
        let enter = ui.input(|i| i.key_pressed(Key::Enter));
        let mut then = Then::Stay;
        match dialog {
            Dialog::Editor(e) => return self.editor(ui, e, fresh),
            Dialog::Settings(p) => return self.settings_dialog(ui, p),
            Dialog::Import(f) => {
                title(ui, icon::VAULT, ACCENT, tr!("Importar um cofre", "Import a vault"));
                ui.label(tr!("As sessões, senhas e chaves do arquivo entram neste cofre. A sua senha mestra e os seus ajustes não mudam.", "The file's sessions, passwords and keys are added to this vault. Your master password and settings stay the same."));
                ui.add(egui::Label::new(RichText::new(f.from.display().to_string()).small().color(weak(ui))).truncate());
                ui.add_space(4.0);
                let edit = TextEdit::singleline(&mut *f.password)
                    .password(true)
                    .hint_text(tr!("Senha mestra do cofre do arquivo", "Master password of the file's vault"))
                    .desired_width(f32::INFINITY);
                let r = ui.add(edit);
                if fresh {
                    r.request_focus();
                }
                ui.checkbox(&mut f.replace, tr!("Se a sessão já existir aqui, trocar pela do arquivo", "If the session already exists here, replace it with the file's"));
                if !f.error.is_empty() {
                    ui.label(RichText::new(&f.error).color(RED));
                }
                buttons(ui, |ui| {
                    if primary(ui, tr!("Importar", "Import"), true).clicked() || enter {
                        match self.import_vault(&f.from, &f.password, f.replace) {
                            Ok(text) => {
                                self.say(text);
                                then = Then::Close;
                            }
                            Err(why) => f.error = why,
                        }
                    }
                    if secondary(ui, tr!("Cancelar", "Cancel")).clicked() {
                        then = Then::Close;
                    }
                });
            }
            Dialog::Company(f) => return self.company_dialog(ui, f, fresh),
            Dialog::Host(_, q) => {
                let mut answer = None;
                let place = if q.port == 22 { q.host.clone() } else { format!("{}:{}", q.host, q.port) };
                if let Some(previous) = &q.previous {
                    title(ui, icon::SHIELD_WARNING, RED, tr!("A identidade do servidor mudou", "The server identity has changed"));
                    ui.label(trf!(
                        "{place} não é mais o mesmo de antes. Pode ter sido reinstalado, ou alguém pode estar se \
                         passando por ele para roubar a sua senha. Só continue se souber o motivo.",
                        "{place} is not the same as before. It may have been reinstalled, or someone may be \
                         impersonating it to steal your password. Only continue if you know why."
                    ));
                    ui.add_space(4.0);
                    ui.label(RichText::new(tr!("Identidade que estava guardada", "Identity saved before")).small().color(weak(ui)));
                    ui.label(RichText::new(previous).monospace().size(12.0));
                } else {
                    title(ui, icon::SHIELD_CHECK, YELLOW, tr!("Primeira vez neste servidor", "First time on this server"));
                    ui.label(trf!(
                        "Ainda não conhecemos {place}. Se puder, confira com o responsável se a identidade abaixo é a dele.",
                        "We don't know {place} yet. If you can, check with whoever runs it that the identity below is theirs."
                    ));
                    ui.add_space(4.0);
                }
                ui.label(RichText::new(trf!("Identidade apresentada ({})", "Identity presented ({})", q.algorithm)).small().color(weak(ui)));
                ui.add(egui::Label::new(RichText::new(&q.fingerprint).monospace().size(12.0)).selectable(true));
                let changed = q.previous.is_some();
                buttons(ui, |ui| {
                    if changed {
                        // The safe answer is the highlighted one.
                        if primary(ui, tr!("Não conectar", "Don't connect"), true).clicked() {
                            answer = Some(HostAnswer::Refuse);
                        }
                        if secondary(ui, tr!("Aceitar a nova identidade", "Accept the new identity")).clicked() {
                            answer = Some(HostAnswer::Always);
                        }
                    } else {
                        if primary(ui, tr!("Confiar e conectar", "Trust and connect"), true).clicked() {
                            answer = Some(HostAnswer::Always);
                        }
                        if secondary(ui, tr!("Só desta vez", "Just this once")).clicked() {
                            answer = Some(HostAnswer::Once);
                        }
                        if secondary(ui, tr!("Cancelar", "Cancel")).clicked() {
                            answer = Some(HostAnswer::Refuse);
                        }
                    }
                });
                if let Some(answer) = answer {
                    if answer == HostAnswer::Always {
                        if let Some(v) = &mut self.vault {
                            v.trust_host(&q.host, q.port, &q.key);
                        }
                        self.save_vault();
                    }
                    let (sender, _) = tokio::sync::oneshot::channel();
                    std::mem::replace(&mut q.answer, sender).send(answer).ok();
                    then = Then::Close;
                }
            }
            Dialog::Secret(_, q, values) => {
                title(ui, icon::KEY, ACCENT, &q.title);
                ui.label(&q.text);
                for (i, ((label, shown), value)) in q.fields.iter().zip(values.iter_mut()).enumerate() {
                    let edit = TextEdit::singleline(value).hint_text(label).password(!shown).desired_width(f32::INFINITY);
                    let r = ui.add(edit);
                    if fresh && i == 0 {
                        r.request_focus();
                    }
                }
                buttons(ui, |ui| {
                    if primary(ui, tr!("Continuar", "Continue"), true).clicked() || enter {
                        let (sender, _) = tokio::sync::oneshot::channel();
                        std::mem::replace(&mut q.answer, sender).send(Some(std::mem::take(values))).ok();
                        then = Then::Close;
                    }
                    if secondary(ui, tr!("Cancelar", "Cancel")).clicked() {
                        then = Then::Close;
                    }
                });
            }
            Dialog::SavePassword(tab, password, name) => {
                let Some(b) = self.tab(*tab).map(|t| t.bookmark.clone()) else { return Then::Close };
                title(ui, icon::VAULT, ACCENT, tr!("Guardar no cofre?", "Save in the vault?"));
                ui.label(if b.id == 0 {
                    trf!(
                        "A conexão {} e a senha ficam guardadas, criptografadas, para a próxima vez.",
                        "The connection {} and its password are saved, encrypted, for next time.",
                        b.address()
                    )
                } else {
                    trf!("Da próxima vez, {} entra sem perguntar a senha.", "Next time, {} signs in without asking for the password.", b.title())
                });
                let mut enter = false;
                if b.name.trim().is_empty() {
                    ui.add_space(4.0);
                    ui.label(tr!("Nome da sessão", "Session name"));
                    let hint = trf!("ex.: Servidor do site (vazio mostra {})", "e.g. Website server (empty shows {})", b.title());
                    let r = ui.add(TextEdit::singleline(name).hint_text(hint).desired_width(f32::INFINITY));
                    enter = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                }
                buttons(ui, |ui| {
                    if primary(ui, tr!("Guardar", "Save"), true).clicked() || enter {
                        if let Some(v) = &mut self.vault {
                            let mut saved = v.bookmark(b.id).cloned().unwrap_or(b);
                            saved.auth = AuthKind::Password;
                            saved.password = std::mem::take(password);
                            if saved.name.trim().is_empty() {
                                saved.name = name.trim().to_owned();
                            }
                            saved.id = v.put(saved.clone());
                            if let Some(t) = self.tabs.iter_mut().find(|t| t.id == *tab) {
                                // A new one was just saved with the tab's name; a known one keeps its own.
                                if t.bookmark.id == 0 {
                                    t.name = None;
                                }
                                t.bookmark = saved;
                            }
                        }
                        self.save_vault();
                        then = Then::Close;
                    }
                    if secondary(ui, tr!("Agora não", "Not now")).clicked() {
                        then = Then::Close;
                    }
                });
            }
            Dialog::Conflict(_, c) => {
                title(ui, icon::FILES, YELLOW, tr!("Esse arquivo já existe", "This file already exists"));
                ui.label(trf!("“{}” já existe no destino. O que fazer?", "“{}” already exists at the destination. What should be done?", c.name));
                let mut answer = None;
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if primary(ui, tr!("Substituir", "Replace"), true).clicked() {
                        answer = Some(Overwrite::Yes);
                    }
                    if secondary(ui, tr!("Pular", "Skip")).clicked() {
                        answer = Some(Overwrite::Skip);
                    }
                    if secondary(ui, tr!("Substituir todos", "Replace all")).clicked() {
                        answer = Some(Overwrite::YesToAll);
                    }
                    if secondary(ui, tr!("Pular todos", "Skip all")).clicked() {
                        answer = Some(Overwrite::SkipAll);
                    }
                });
                if let Some(a) = answer {
                    let (sender, _) = tokio::sync::oneshot::channel();
                    std::mem::replace(&mut c.answer, sender).send(a).ok();
                    then = Then::Close;
                }
            }
            Dialog::Paste(text) => {
                let lines = text.lines().count();
                let count = self.tabs.iter().filter(|t| t.casts() && t.connected()).count();
                title(ui, icon::CLIPBOARD_TEXT, YELLOW, tr!("Colar várias linhas?", "Paste several lines?"));
                let place = if self.multi { trf!("{count} terminais", "{count} terminals") } else { tr!("o terminal", "the terminal").into() };
                let s = if lines == 1 { tr!("linha", "line") } else { tr!("linhas", "lines") };
                ui.label(trf!("{lines} {s} para {place}. Cada linha pode ser executada na hora.", "{lines} {s} to {place}. Each line may run right away."));
                egui::ScrollArea::both().max_height(180.0).show(ui, |ui| {
                    let preview: String = text.chars().take(4000).collect();
                    ui.label(RichText::new(preview).monospace().size(12.0));
                });
                buttons(ui, |ui| {
                    if primary(ui, tr!("Colar", "Paste"), true).clicked() || (enter && !fresh) {
                        self.deliver(&Input::Paste(std::mem::take(text)));
                        then = Then::Close;
                    }
                    if secondary(ui, tr!("Cancelar", "Cancel")).clicked() {
                        then = Then::Close;
                    }
                });
            }
            Dialog::Name(tab, kind, name) => {
                let (heading, button) = match kind {
                    NameKind::Tab => (tr!("Nome da aba", "Tab name"), tr!("Renomear", "Rename")),
                    NameKind::Saved(_) => (tr!("Nome da sessão", "Session name"), tr!("Salvar", "Save")),
                    NameKind::Folder => (tr!("Nova pasta", "New folder"), tr!("Criar", "Create")),
                    NameKind::File => (tr!("Novo arquivo", "New file"), tr!("Criar", "Create")),
                    NameKind::Rename(_) => (tr!("Renomear", "Rename"), tr!("Renomear", "Rename")),
                };
                title(ui, icon::PENCIL_SIMPLE, ACCENT, heading);
                let r = ui.add(TextEdit::singleline(name).hint_text(tr!("Nome", "Name")).desired_width(f32::INFINITY));
                if fresh {
                    r.request_focus();
                }
                let clean = name.trim().to_owned();
                let is_tab = matches!(kind, NameKind::Tab | NameKind::Saved(_));
                if matches!(kind, NameKind::Tab) {
                    let text = tr!("Vale só para esta aba, enquanto ela estiver aberta. O nome da sessão salva não muda. Deixe vazio para voltar a ele.", "Only for this tab, while it is open. The saved session keeps its name. Leave empty to go back to it.");
                    ui.label(RichText::new(text).small().color(weak(ui)));
                } else if is_tab {
                    let text = tr!("Aparece na aba e na lista de sessões. Deixe vazio para mostrar o endereço.", "Shown on the tab and in the session list. Leave empty to show the address.");
                    ui.label(RichText::new(text).small().color(weak(ui)));
                }
                let good = is_tab || !(clean.is_empty() || clean.contains('/') || clean == "." || clean == "..");
                if !good && !clean.is_empty() {
                    ui.label(RichText::new(tr!("Esse nome não pode ser usado.", "This name can't be used.")).color(RED));
                }
                buttons(ui, |ui| {
                    if primary(ui, button, good).clicked() || (enter && good) {
                        let saved = match kind {
                            NameKind::Saved(id) => Some(*id),
                            _ => None,
                        };
                        if let Some(id) = saved {
                            self.name_session(id, &clean);
                        } else if let Some(t) = self.tab_mut(*tab) {
                            let new = t.files.full_path(clean.as_bytes());
                            match (&kind, new) {
                                // Never in the vault: the name lasts while the tab is open.
                                (NameKind::Tab, _) => t.name = Some(clean).filter(|c| !c.is_empty()),
                                (NameKind::Folder, Some(p)) => t.sftp(SftpCommand::NewFolder(p)),
                                (NameKind::File, Some(p)) => t.sftp(SftpCommand::NewFile(p)),
                                (NameKind::Rename(from), Some(p)) if from.as_bytes() != p.as_bytes() => {
                                    t.sftp(SftpCommand::Rename(from.clone(), p))
                                }
                                _ => {}
                            }
                        }
                        then = Then::Close;
                    }
                    if secondary(ui, tr!("Cancelar", "Cancel")).clicked() {
                        then = Then::Close;
                    }
                });
            }
            Dialog::Delete(tab, files) => {
                title(ui, icon::TRASH, RED, tr!("Apagar do servidor?", "Delete from the server?"));
                let what = match files.as_slice() {
                    [one] => format!("“{}”", sftp::file_name(one)),
                    many => trf!("{} itens", "{} items", many.len()),
                };
                ui.label(trf!(
                    "{what} será apagado de vez, com tudo o que houver dentro. Não há lixeira no servidor.",
                    "{what} will be deleted for good, with everything inside it. The server has no trash."
                ));
                buttons(ui, |ui| {
                    if primary(ui, tr!("Apagar", "Delete"), true).clicked() {
                        if let Some(t) = self.tab(*tab) {
                            t.sftp(SftpCommand::Delete(std::mem::take(files)));
                        }
                        then = Then::Close;
                    }
                    if secondary(ui, tr!("Cancelar", "Cancel")).clicked() {
                        then = Then::Close;
                    }
                });
            }
            Dialog::RemoveBookmark(id) => {
                let name = self.vault.as_ref().and_then(|v| v.bookmark(*id)).map(|b| b.title()).unwrap_or_default();
                title(ui, icon::TRASH, RED, tr!("Apagar esta conexão?", "Delete this connection?"));
                ui.label(trf!(
                    "“{name}” sai do cofre junto com a senha e a chave guardadas nela.",
                    "“{name}” is removed from the vault along with the password and key saved in it."
                ));
                buttons(ui, |ui| {
                    if primary(ui, tr!("Apagar", "Delete"), true).clicked() {
                        if let Some(v) = &mut self.vault {
                            v.remove(*id);
                        }
                        self.save_vault();
                        then = Then::Close;
                    }
                    if secondary(ui, tr!("Cancelar", "Cancel")).clicked() {
                        then = Then::Close;
                    }
                });
            }
            Dialog::Edited(tab, remote, local) => {
                title(ui, icon::UPLOAD_SIMPLE, ACCENT, tr!("Enviar as alterações?", "Upload the changes?"));
                ui.label(trf!(
                    "Você alterou “{}”. Enviar a nova versão para o servidor?",
                    "You changed “{}”. Upload the new version to the server?",
                    sftp::file_name(remote)
                ));
                buttons(ui, |ui| {
                    if primary(ui, tr!("Enviar", "Upload"), true).clicked() {
                        if let Some(t) = self.tab(*tab) {
                            t.sftp(SftpCommand::Replace { file: local.clone(), to: remote.clone() });
                        }
                        then = Then::Close;
                    }
                    if secondary(ui, tr!("Agora não", "Not now")).clicked() {
                        then = Then::Close;
                    }
                });
            }
            Dialog::CloseBusy(tab) => {
                title(ui, icon::WARNING, YELLOW, tr!("Há uma transferência em andamento", "A transfer is in progress"));
                ui.label(tr!("Fechar esta aba cancela a transferência.", "Closing this tab cancels the transfer."));
                buttons(ui, |ui| {
                    if primary(ui, tr!("Continuar transferindo", "Keep transferring"), true).clicked() {
                        then = Then::Close;
                    }
                    if secondary(ui, tr!("Fechar assim mesmo", "Close anyway")).clicked() {
                        if let Some(t) = self.tab_mut(*tab) {
                            for t in t.files.transfers.drain(..) {
                                t.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                            }
                        }
                        self.actions.push(crate::app::Action::Close(*tab));
                        then = Then::Close;
                    }
                });
            }
            Dialog::Leave(open) => {
                title(ui, icon::WARNING, YELLOW, tr!("Sair do programa?", "Quit the program?"));
                let s = if *open == 1 { tr!("Há uma conexão aberta", "There is an open connection") } else { tr!("Há conexões abertas", "There are open connections") };
                ui.label(trf!("{s} ({open}). Sair encerra tudo o que estiver rodando nelas.", "{s} ({open}). Quitting ends everything running in them."));
                buttons(ui, |ui| {
                    if primary(ui, tr!("Sair", "Quit"), true).clicked() {
                        self.leave(ui.ctx());
                        then = Then::Close;
                    }
                    if secondary(ui, tr!("Ficar", "Stay")).clicked() {
                        then = Then::Close;
                    }
                });
            }
            Dialog::Help => {
                title(ui, icon::KEYBOARD, ACCENT, tr!("Atalhos de teclado", "Keyboard shortcuts"));
                egui::Grid::new("keys").num_columns(2).spacing([24.0, 6.0]).striped(true).show(ui, |ui| {
                    for (what, keys) in shortcuts() {
                        ui.label(*what);
                        ui.label(RichText::new(*keys).monospace().size(12.0));
                        ui.end_row();
                    }
                });
                let tip = tr!("Selecionar no terminal já copia; o botão direito cola. Arraste arquivos para a janela para enviá-los.", "Selecting in the terminal copies; right-click pastes. Drag files onto the window to upload them.");
                ui.label(RichText::new(tip).color(weak(ui)));
                let mut licenses = false;
                buttons(ui, |ui| {
                    if primary(ui, tr!("Fechar", "Close"), true).clicked() || (enter && !fresh) {
                        then = Then::Close;
                    }
                    licenses = secondary(ui, tr!("Licenças", "Licenses")).clicked();
                });
                if licenses {
                    *dialog = Dialog::Licenses;
                }
            }
            Dialog::Licenses => {
                ui.set_width(640.0);
                title(ui, icon::SCROLL, ACCENT, tr!("Licenças", "Licenses"));
                ui.label(trf!(
                    "MAO-SSHClient {}, licença MIT. Ele usa as bibliotecas de código aberto abaixo, cada uma com a própria licença.",
                    "MAO-SSHClient {}, MIT license. It uses the open-source libraries below, each under its own license.",
                    env!("CARGO_PKG_VERSION")
                ));
                ui.add_space(4.0);
                let lines: Vec<&str> = crate::THIRD_PARTY_LICENSES.lines().collect();
                let row = ui.text_style_height(&egui::TextStyle::Monospace);
                egui::Frame::group(ui.style()).show(ui, |ui| {
                    egui::ScrollArea::vertical().max_height(380.0).auto_shrink([false, true]).show_rows(ui, row, lines.len(), |ui, rows| {
                        for line in &lines[rows] {
                            ui.add(egui::Label::new(RichText::new(*line).monospace()).extend());
                        }
                    });
                });
                buttons(ui, |ui| {
                    if primary(ui, tr!("Fechar", "Close"), true).clicked() || (enter && !fresh) {
                        then = Then::Close;
                    }
                });
            }
        }
        then
    }

    fn editor(&mut self, ui: &mut Ui, e: &mut Editor, fresh: bool) -> Then {
        ui.set_width(480.0);
        let mut then = Then::Stay;
        title(ui, icon::PLUGS_CONNECTED, ACCENT, if e.b.id == 0 { tr!("Nova sessão", "New session") } else { tr!("Editar a sessão", "Edit session") });
        let (folders, others) = match &self.vault {
            Some(v) => {
                let mut f: Vec<String> = v.data.bookmarks.iter().map(|b| b.folder.clone()).filter(|f| !f.is_empty()).collect();
                f.sort();
                f.dedup();
                let o: Vec<(u64, String)> =
                    v.data.bookmarks.iter().filter(|b| b.id != e.b.id && b.kind == Kind::Ssh).map(|b| (b.id, b.title())).collect();
                (f, o)
            }
            None => Default::default(),
        };
        let wide = 330.0;
        egui::Grid::new("editor").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
            ui.label(tr!("Nome da sessão", "Session name"));
            let r = ui.add(TextEdit::singleline(&mut e.b.name).hint_text(tr!("ex.: Servidor do site", "e.g. Website server")).desired_width(wide));
            if fresh {
                r.request_focus();
            }
            ui.end_row();
            ui.label(tr!("Tipo", "Type"));
            ui.horizontal(|ui| {
                let mut kinds = vec![Kind::Ssh, Kind::local()];
                // One saved on another system keeps its type here.
                if !kinds.contains(&e.b.kind) {
                    kinds.push(e.b.kind);
                }
                for kind in kinds {
                    if ui.radio_value(&mut e.b.kind, kind, kind.label()).changed() {
                        e.error.clear();
                    }
                }
            });
            ui.end_row();
            match e.b.kind {
                Kind::Ssh => self.server_fields(ui, e, wide),
                Kind::Wsl => wsl_fields(ui, e, wide),
                Kind::Terminal => {}
            }
            ui.label(tr!("Pasta", "Folder"));
            ui.horizontal(|ui| {
                ui.add(TextEdit::singleline(&mut e.b.folder).hint_text(tr!("ex.: Clientes/Produção", "e.g. Clients/Production")).desired_width(wide - 32.0));
                ui.menu_button(icon::CARET_DOWN, |ui| {
                    if folders.is_empty() {
                        ui.label(RichText::new(tr!("Nenhuma pasta ainda", "No folders yet")).color(weak(ui)));
                    }
                    for f in folders {
                        if ui.button(&f).clicked() {
                            e.b.folder = f;
                        }
                    }
                });
            });
            ui.end_row();
        });
        ui.add_space(4.0);
        egui::CollapsingHeader::new(tr!("Mais opções", "More options"))
            .id_salt("more-options")
            .default_open(e.b.jump.is_some() || !e.b.command.is_empty())
            .show(ui, |ui| {
            egui::Grid::new("editor-more").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                let ssh = e.b.kind == Kind::Ssh;
                if ssh {
                    ui.label(tr!("Servidor de salto", "Jump host"));
                    let current = others.iter().find(|o| Some(o.0) == e.b.jump).map_or(tr!("nenhum", "none"), |o| o.1.as_str());
                    egui::ComboBox::from_id_salt("jump").width(300.0).selected_text(current).show_ui(ui, |ui| {
                        ui.selectable_value(&mut e.b.jump, None, tr!("nenhum", "none"));
                        for (id, name) in &others {
                            ui.selectable_value(&mut e.b.jump, Some(*id), name);
                        }
                    });
                    ui.end_row();
                }
                ui.label(tr!("Ao entrar, executar", "Run on sign-in"));
                ui.add(TextEdit::singleline(&mut e.b.command).hint_text(tr!("um comando, opcional", "a command, optional")).desired_width(300.0));
                ui.end_row();
                ui.label(tr!("Pasta inicial", "Start folder"));
                ui.add(TextEdit::singleline(&mut e.b.remote_dir).hint_text(if ssh { tr!("do navegador de arquivos", "for the file browser") } else { tr!("se vazia, a sua pasta pessoal", "if empty, your home folder") }).desired_width(300.0));
                ui.end_row();
                ui.label(tr!("Anotações", "Notes"));
                ui.add(TextEdit::multiline(&mut e.b.notes).desired_rows(2).desired_width(300.0));
                ui.end_row();
            });
        });
        if !e.error.is_empty() {
            ui.label(RichText::new(&e.error).color(RED));
        }
        buttons(ui, |ui| {
            // A session saved from its own tab is already connected.
            let connect = e.from_tab.is_none() && primary(ui, tr!("Salvar e conectar", "Save and connect"), true).clicked();
            let save = if e.from_tab.is_some() { primary(ui, tr!("Salvar", "Save"), true) } else { secondary(ui, tr!("Salvar", "Save")) }.clicked();
            if secondary(ui, tr!("Cancelar", "Cancel")).clicked() {
                then = Then::Close;
            }
            if save || connect {
                match e.check() {
                    Ok(mut b) => {
                        if let Some(v) = &mut self.vault {
                            b.id = v.put(b.clone());
                        }
                        if let Some(t) = e.from_tab.and_then(|id| self.tab_mut(id)) {
                            t.bookmark.id = b.id;
                            // It was saved with the name the tab had.
                            t.name = None;
                        }
                        self.name_session(b.id, &b.name);
                        if connect {
                            self.actions.push(Action::Open(b.id));
                        }
                        then = Then::Close;
                    }
                    Err(why) => e.error = why,
                }
            }
        });
        then
    }

    /// Where an SSH session goes and how it signs in.
    fn server_fields(&mut self, ui: &mut Ui, e: &mut Editor, wide: f32) {
        ui.label(tr!("Servidor *", "Server *"));
        ui.horizontal(|ui| {
            ui.add(TextEdit::singleline(&mut e.b.host).hint_text(tr!("endereço ou IP", "address or IP")).desired_width(210.0));
            ui.label(tr!("Porta", "Port"));
            ui.add(TextEdit::singleline(&mut e.port).desired_width(58.0));
        });
        ui.end_row();
        ui.label(tr!("Usuário", "User"));
        ui.add(TextEdit::singleline(&mut e.b.user).hint_text(tr!("se vazio, pergunta ao conectar", "if empty, asks when connecting")).desired_width(wide));
        ui.end_row();
        ui.label(tr!("Entrar com", "Sign in with"));
        ui.horizontal(|ui| {
            ui.radio_value(&mut e.b.auth, AuthKind::Password, tr!("Senha", "Password"));
            ui.radio_value(&mut e.b.auth, AuthKind::Key, tr!("Chave privada", "Private key"));
            ui.radio_value(&mut e.b.auth, AuthKind::Ask, tr!("Perguntar sempre", "Always ask"));
        });
        ui.end_row();
        match e.b.auth {
            AuthKind::Password => {
                ui.label(tr!("Senha", "Password"));
                ui.horizontal(|ui| {
                    let edit = TextEdit::singleline(&mut e.b.password)
                        .password(!e.show_password)
                        .hint_text(tr!("se vazia, pergunta ao conectar", "if empty, asks when connecting"))
                        .desired_width(wide - 32.0);
                    ui.add(edit);
                    let eye = if e.show_password { icon::EYE_SLASH } else { icon::EYE };
                    if theme::icon_button(ui, eye, None, tr!("Mostrar a senha", "Show the password")).clicked() {
                        e.show_password = !e.show_password;
                    }
                });
                ui.end_row();
            }
            AuthKind::Key => {
                ui.label(tr!("Chave", "Key"));
                ui.horizontal(|ui| {
                    // From the vault, called by its session's name, or from a file.
                    let keys = self.vault.as_ref().map(|v| v.keys()).unwrap_or_default();
                    let current = if e.b.key_text.is_empty() {
                        tr!("Escolher do cofre", "Choose from the vault").to_owned()
                    } else {
                        let known = self.vault.as_ref().and_then(|v| v.key_name(&e.b.key_text));
                        known.unwrap_or_else(|| e.b.key_name.clone())
                    };
                    let mut chosen = None;
                    egui::ComboBox::from_id_salt("key").width(170.0).truncate().selected_text(&current).show_ui(ui, |ui| {
                        if keys.is_empty() {
                            ui.label(RichText::new(tr!("Nenhuma chave no cofre ainda", "No keys in the vault yet")).color(weak(ui)));
                        }
                        for (id, name) in keys {
                            if ui.selectable_label(name == current, format!("{}  {name}", icon::KEY)).clicked() {
                                chosen = Some(id);
                            }
                        }
                    });
                    if let Some(from) = chosen.and_then(|id| self.vault.as_ref()?.bookmark(id)) {
                        e.b.key_text = from.key_text.clone();
                        e.b.key_name = from.key_name.clone();
                        e.b.passphrase = from.passphrase.clone();
                        e.error.clear();
                    }
                    if ui.button(format!("{}  {}", icon::FILE, tr!("Usar arquivo…", "Use a file…"))).clicked() {
                        let file = rfd::AsyncFileDialog::new().set_title(tr!("Arquivo da chave privada", "Private key file")).pick_file();
                        self.pick(ui.ctx(), async move {
                            let file = file.await?;
                            let name = file.file_name();
                            let size = std::fs::metadata(file.path()).map(|m| m.len()).unwrap_or(0);
                            if size > 256 * 1024 {
                                return Some(Message::Error(tr!("Esse arquivo é grande demais para ser uma chave.", "This file is too big to be a key.").into()));
                            }
                            Some(match std::fs::read_to_string(file.path()) {
                                Ok(text) => Message::KeyPicked { name, text },
                                Err(_) => Message::Error(tr!("Esse arquivo não parece ser uma chave privada.", "This file doesn't look like a private key.").into()),
                            })
                        });
                    }
                    if !e.b.key_text.is_empty() {
                        ui.label(RichText::new(icon::CHECK_CIRCLE).color(GREEN));
                    }
                });
                ui.end_row();
                ui.label(tr!("Frase da chave", "Passphrase"));
                let edit = TextEdit::singleline(&mut e.b.passphrase)
                    .password(true)
                    .hint_text(tr!("só se a chave tiver uma", "only if the key has one"))
                    .desired_width(wide);
                ui.add(edit);
                ui.end_row();
            }
            AuthKind::Ask => {}
        }
    }

    fn company_dialog(&mut self, ui: &mut Ui, f: &mut CompanyForm, fresh: bool) -> Then {
        ui.set_width(480.0);
        let mut then = Then::Stay;
        let enter = ui.input(|i| i.key_pressed(Key::Enter));
        title(ui, icon::VAULT, ACCENT, tr!("Vault da empresa", "The company's Vault"));
        if let Some(session) = &self.company.session {
            ui.label(trf!("Você entrou como {} em {}.", "You are signed in as {} at {}.", session.who(), f.c.address));
            ui.label(RichText::new(tr!("Os servidores liberados para você aparecem na lista de sessões.", "The servers you have access to appear in the session list.")).color(weak(ui)));
            buttons(ui, |ui| {
                if primary(ui, tr!("Fechar", "Close"), true).clicked() {
                    then = Then::Close;
                }
                if secondary(ui, tr!("Sair do Vault", "Sign out of the Vault")).clicked() {
                    self.actions.push(Action::CompanyLeave);
                    then = Then::Close;
                }
            });
            return then;
        }
        let text = tr!(
            "Entre com a sua conta para ver os servidores liberados para você. O Vault assina cada acesso \
             por alguns minutos: nenhuma chave de servidor passa por aqui.",
            "Sign in with your account to see the servers you have access to. The Vault signs each access \
             for a few minutes: no server key passes through here."
        );
        ui.label(RichText::new(text).color(weak(ui)));
        ui.add_space(6.0);
        let busy = self.company.busy;
        let wide = 330.0;
        ui.add_enabled_ui(!busy, |ui| {
            egui::Grid::new("company").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                ui.label(tr!("Endereço *", "Address *"));
                let r = ui.add(TextEdit::singleline(&mut f.c.address).hint_text(tr!("https://vault.empresa:8200", "https://vault.company:8200")).desired_width(wide));
                if fresh && !f.known {
                    r.request_focus();
                }
                ui.end_row();
                ui.label(tr!("Entrar com", "Sign in with"));
                egui::ComboBox::from_id_salt("company-method").width(wide).selected_text(f.c.method.label()).show_ui(ui, |ui| {
                    for (method, label) in Method::all() {
                        ui.selectable_value(&mut f.c.method, method, label);
                    }
                });
                ui.end_row();
                if matches!(f.c.method, Method::Userpass | Method::Ldap) {
                    ui.label(tr!("Usuário *", "User *"));
                    ui.add(TextEdit::singleline(&mut f.c.user).desired_width(wide));
                    ui.end_row();
                }
                if f.c.method == Method::Oidc {
                    ui.label("");
                    ui.label(RichText::new(tr!("A página de entrada da empresa abre no navegador.", "The company's sign-in page opens in the browser.")).color(weak(ui)));
                } else {
                    ui.label(if f.c.method == Method::Token { "Token *" } else { tr!("Senha *", "Password *") });
                    let edit = TextEdit::singleline(&mut *f.secret).password(true).hint_text(tr!("não é guardado no computador", "not saved on this computer")).desired_width(wide);
                    let r = ui.add(edit);
                    if fresh && f.known {
                        r.request_focus();
                    }
                }
                ui.end_row();
            });
            if f.c.address.trim().to_lowercase().starts_with("http://") {
                let text = format!("{}  {}", icon::WARNING, tr!("Sem https, a sua senha passa pela rede sem proteção.", "Without https, your password crosses the network unprotected."));
                ui.label(RichText::new(text).color(YELLOW));
            }
            ui.add_space(4.0);
            let setup = tr!("Configuração (peça ao administrador do Vault)", "Configuration (ask the Vault administrator)");
            // A fixed id, so changing the language keeps it open or closed.
            egui::CollapsingHeader::new(setup).id_salt("company-setup").default_open(!f.known).show(ui, |ui| {
                egui::Grid::new("company-more").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                    let usual = company::Config::default();
                    let login = f.c.method.usual_mount();
                    let mut row = |label: &str, value: &mut String, hint: &str| {
                        ui.label(label);
                        ui.add(TextEdit::singleline(value).hint_text(hint).desired_width(270.0));
                        ui.end_row();
                    };
                    row(tr!("Lista de servidores", "Server list"), &mut f.c.servers, &usual.servers);
                    row(tr!("Assinatura SSH", "SSH signing"), &mut f.c.ssh_mount, &usual.ssh_mount);
                    row(tr!("Função que assina", "Signing role"), &mut f.c.ssh_role, &usual.ssh_role);
                    if f.c.method != Method::Token {
                        row(tr!("Caminho do login", "Login path"), &mut f.c.mount, login);
                    }
                    if f.c.method == Method::Oidc {
                        row(tr!("Função do login", "Login role"), &mut f.c.oidc_role, tr!("vazio usa a padrão", "empty uses the default"));
                    }
                    row("Namespace", &mut f.c.namespace, tr!("só no Vault Enterprise", "Vault Enterprise only"));
                    ui.label(tr!("Certificado", "Certificate"));
                    ui.horizontal(|ui| {
                        if ui.button(format!("{}  {}", icon::FILE, tr!("Escolher arquivo…", "Choose a file…"))).clicked() {
                            let file = rfd::AsyncFileDialog::new().set_title(tr!("Certificado da empresa (PEM)", "Company certificate (PEM)")).pick_file();
                            self.pick(ui.ctx(), async move {
                                let file = file.await?;
                                let small = std::fs::metadata(file.path()).is_ok_and(|m| m.len() <= 1024 * 1024);
                                let text = std::fs::read_to_string(file.path()).ok().filter(|_| small);
                                Some(Message::CaPicked(text.unwrap_or_default()))
                            });
                        }
                        if f.c.ca.is_empty() {
                            ui.label(RichText::new(tr!("o deste computador", "this computer's")).color(weak(ui)));
                        } else {
                            ui.label(RichText::new(icon::CHECK_CIRCLE).color(GREEN));
                            if theme::icon_button(ui, icon::X, None, tr!("Usar os certificados deste computador", "Use this computer's certificates")).clicked() {
                                f.c.ca.clear();
                            }
                        }
                    });
                    ui.end_row();
                    if f.known {
                        ui.label("");
                        if ui.button(tr!("Esquecer este Vault", "Forget this Vault")).clicked() {
                            if let Some(v) = &mut self.vault {
                                v.data.company = Default::default();
                            }
                            self.save_vault();
                            then = Then::Close;
                        }
                        ui.end_row();
                    }
                });
            });
        });
        let error = if f.error.is_empty() { &self.company.error } else { &f.error };
        if !error.is_empty() && !busy {
            ui.label(RichText::new(sentence(error)).color(RED));
        }
        buttons(ui, |ui| {
            if (primary(ui, tr!("Entrar", "Sign in"), !busy).clicked() || enter) && !busy {
                f.error.clear();
                match f.c.check() {
                    Ok(_) if f.c.method != Method::Oidc && f.secret.is_empty() => {
                        f.error = if f.c.method == Method::Token { tr!("Cole o token.", "Paste the token.") } else { tr!("Digite a senha.", "Type the password.") }.into();
                    }
                    Ok(config) => {
                        f.c = config.clone();
                        if let Some(v) = &mut self.vault {
                            v.data.company = config.clone();
                        }
                        self.save_vault();
                        self.company_enter(ui.ctx(), config, std::mem::take(&mut f.secret));
                    }
                    Err(e) => f.error = e,
                }
            }
            if secondary(ui, tr!("Cancelar", "Cancel")).clicked() {
                then = Then::Close;
            }
            if busy {
                let text = if f.c.method == Method::Oidc { tr!("Esperando o navegador…", "Waiting for the browser…") } else { tr!("Entrando…", "Signing in…") };
                ui.label(text);
                ui.spinner();
            }
        });
        then
    }

    fn settings_dialog(&mut self, ui: &mut Ui, change: &mut PasswordChange) -> Then {
        ui.set_width(480.0);
        let mut then = Then::Stay;
        title(ui, icon::GEAR_SIX, ACCENT, tr!("Ajustes", "Settings"));
        let before = self.settings.clone();
        egui::ScrollArea::vertical().max_height((ui.ctx().content_rect().height() - 190.0).max(200.0)).show(ui, |ui| {
            ui.set_width(470.0);
            // Per computer, not in the vault: kept by `i18n::choose` in a file of its own.
            let current = *change.language.get_or_insert_with(i18n::choice);
            let mut picked = None;
            ui.horizontal(|ui| {
                ui.label(tr!("Idioma", "Language"));
                let auto = tr!("Automático (o do sistema)", "Automatic (the system's)");
                let shown = match current {
                    Choice::Auto => auto,
                    Choice::Pinned(lang) => lang.name(),
                };
                egui::ComboBox::from_id_salt("language").width(220.0).selected_text(shown).show_ui(ui, |ui| {
                    let options = [(Choice::Auto, auto), (Choice::Pinned(Lang::Pt), Lang::Pt.name()), (Choice::Pinned(Lang::En), Lang::En.name())];
                    for (choice, label) in options {
                        if ui.selectable_label(choice == current, label).clicked() && choice != current {
                            picked = Some(choice);
                        }
                    }
                });
            });
            if let Some(choice) = picked {
                change.language = Some(choice);
                if let Err(e) = i18n::choose(choice) {
                    self.say(trf!(
                        "O idioma mudou, mas não foi possível guardá-lo para a próxima vez: {e}",
                        "The language changed, but it couldn't be saved for next time: {e}"
                    ));
                }
                ui.ctx().request_repaint();
            }
            ui.add_space(6.0);
            ui.strong(tr!("Atualizações", "Updates"));
            ui.checkbox(&mut self.settings.check_updates, tr!("Procurar uma versão nova ao abrir o programa", "Look for a new version when the program opens"));
            ui.horizontal(|ui| {
                let idle = self.update != update::State::Checking;
                if ui.add_enabled(idle, egui::Button::new(tr!("Verificar agora", "Check now"))).clicked() {
                    self.actions.push(Action::CheckUpdate);
                }
                let this = env!("CARGO_PKG_VERSION");
                match &self.update {
                    update::State::Unknown => drop(ui.label(trf!("Esta é a versão {this}.", "This is version {this}."))),
                    update::State::Checking => {
                        ui.spinner();
                        ui.label(tr!("Verificando…", "Checking…"));
                    }
                    update::State::Current => {
                        let text = trf!("Você já tem a versão mais nova ({this}).", "You already have the newest version ({this}).");
                        ui.label(RichText::new(text).color(GREEN));
                    }
                    update::State::Newer(version) => {
                        if ui.button(trf!("{}  Baixar a versão {version}", "{}  Download version {version}", icon::DOWNLOAD_SIMPLE)).clicked() {
                            self.actions.push(Action::GetUpdate);
                        }
                        ui.label(trf!("Você tem a {this}.", "You have {this}."));
                    }
                    update::State::Failed(why) => {
                        ui.add(egui::Label::new(RichText::new(trf!("Não deu certo: {why}", "It didn't work: {why}")).color(RED)).wrap());
                    }
                }
            });
            ui.add_space(6.0);
            let s = &mut self.settings;
            ui.strong("Terminal");
            ui.horizontal(|ui| {
                ui.label(tr!("Tamanho da letra", "Font size"));
                ui.add(egui::DragValue::new(&mut s.font_size).range(6.0..=120.0).speed(0.2).fixed_decimals(0));
                ui.label(tr!("Linhas guardadas", "Scrollback lines"));
                ui.add(egui::DragValue::new(&mut s.scrollback).range(60..=360_000).speed(500.0));
            });
            ui.checkbox(&mut s.copy_on_select, tr!("Copiar ao selecionar com o mouse", "Copy on mouse selection"));
            ui.checkbox(&mut s.right_click_paste, tr!("Colar com o botão direito ou do meio", "Paste with the right or middle button"));
            ui.checkbox(&mut s.ctrl_v_pastes, tr!("Ctrl+V também cola", "Ctrl+V also pastes"));
            ui.checkbox(&mut s.confirm_multiline_paste, tr!("Perguntar antes de colar várias linhas", "Ask before pasting several lines"));
            ui.add_space(6.0);
            ui.strong(tr!("Conexão e arquivos", "Connection and files"));
            ui.checkbox(&mut s.keepalive, tr!("Manter a conexão viva (um sinal a cada 60 segundos)", "Keep the connection alive (a signal every 60 seconds)"));
            ui.checkbox(&mut s.keep_dates, tr!("Manter a data dos arquivos ao transferir", "Keep file dates when transferring"));
            ui.checkbox(&mut s.show_hidden, tr!("Mostrar arquivos ocultos", "Show hidden files"));
            ui.add_space(6.0);
            ui.strong(tr!("Saída das sessões", "Session output"));
            ui.checkbox(&mut s.record, tr!("Salvar em arquivo a saída de cada sessão", "Save each session's output to a file"));
            let mut act = None;
            ui.add_enabled_ui(s.record, |ui| {
                ui.horizontal(|ui| {
                    ui.label(tr!("Pasta", "Folder"));
                    let usual = record::usual_folder().display().to_string();
                    ui.add(TextEdit::singleline(&mut s.record_folder).hint_text(usual).desired_width(270.0));
                    if ui.button(tr!("Escolher…", "Choose…")).clicked() {
                        act = Some(Folder::Pick);
                    }
                    if theme::icon_button(ui, icon::FOLDER_OPEN, None, tr!("Abrir a pasta", "Open the folder")).clicked() {
                        act = Some(Folder::Show);
                    }
                });
                let place = record::folder(&s.record_folder);
                if place.is_none() {
                    let text = trf!(
                        "Essa pasta não vale neste computador; será usada {}.",
                        "This folder isn't valid on this computer; {} will be used.",
                        record::usual_folder().display()
                    );
                    ui.label(RichText::new(text).small().color(YELLOW));
                }
                let text = tr!(
                    "Um arquivo por sessão, como Servidor-20261231-235959.log. É texto comum, sem criptografia: \
                     tudo o que aparece no terminal fica legível nele.",
                    "One file per session, like Server-20261231-235959.log. It is plain text, not encrypted: \
                     everything shown in the terminal can be read in it."
                );
                ui.label(RichText::new(text).small().color(weak(ui)));
            });
            let folder = record::folder(&s.record_folder).unwrap_or_else(record::usual_folder);
            match act {
                Some(Folder::Pick) => {
                    let mut dialog = rfd::AsyncFileDialog::new().set_title(tr!("Salvar a saída das sessões em qual pasta?", "Save session output in which folder?"));
                    if folder.is_dir() {
                        dialog = dialog.set_directory(&folder);
                    }
                    let picked = dialog.pick_folder();
                    self.pick(ui.ctx(), async move { picked.await.map(|f| Message::RecordFolder(f.path().to_owned())) });
                }
                Some(Folder::Show) => {
                    let opened = std::fs::create_dir_all(&folder).and_then(|()| open::that_detached(&folder));
                    if let Err(e) = opened {
                        self.say(trf!("Não foi possível abrir a pasta: {e}", "Couldn't open the folder: {e}"));
                    }
                }
                None => {}
            }
            let s = &mut self.settings;
            ui.add_space(6.0);
            ui.strong(tr!("Cofre", "Vault"));
            ui.horizontal(|ui| {
                ui.label(tr!("Bloquear sozinho depois de", "Lock automatically after"));
                ui.add(egui::DragValue::new(&mut s.lock_minutes).range(0..=240));
                ui.label(if s.lock_minutes == 0 { tr!("minutos (desligado)", "minutes (off)") } else { tr!("minutos sem uso", "minutes idle") });
            });
            ui.horizontal(|ui| {
                if ui.button(format!("{}  {}", icon::EXPORT, tr!("Exportar o cofre…", "Export the vault…"))).clicked() {
                    let name = trf!("mao-sshclient-cofre-{}.json", "mao-sshclient-vault-{}.json", chrono::Local::now().format("%Y%m%d"));
                    let file = rfd::AsyncFileDialog::new()
                        .set_title(tr!("Exportar o cofre", "Export the vault"))
                        .add_filter(tr!("Cofre", "Vault"), &["json"])
                        .set_file_name(name)
                        .save_file();
                    self.pick(ui.ctx(), async move { file.await.map(|f| Message::VaultExport(f.path().to_owned())) });
                }
                if ui.button(format!("{}  {}", icon::DOWNLOAD_SIMPLE, tr!("Importar um cofre…", "Import a vault…"))).clicked() {
                    self.pick_vault(ui.ctx());
                }
            });
            ui.label(RichText::new(tr!("O arquivo exportado continua criptografado e abre com a senha mestra de agora.", "The exported file stays encrypted and opens with the current master password.")).small().color(weak(ui)));
            egui::CollapsingHeader::new(tr!("Trocar a senha mestra", "Change the master password")).id_salt("password").show(ui, |ui| {
                for (value, hint) in [
                    (&mut change.current, tr!("Senha atual", "Current password")),
                    (&mut change.new, tr!("Nova senha", "New password")),
                    (&mut change.again, tr!("Repita a nova senha", "Repeat the new password")),
                ] {
                    ui.add(TextEdit::singleline(value).password(true).hint_text(hint).desired_width(280.0));
                }
                if ui.button(tr!("Trocar", "Change")).clicked() {
                    change.result = Some(self.change_password(&change.current, &change.new, &change.again));
                    if matches!(change.result, Some(Ok(()))) {
                        (change.current, change.new, change.again) = Default::default();
                    }
                }
                match &change.result {
                    Some(Ok(())) => drop(ui.label(RichText::new(tr!("Senha trocada.", "Password changed.")).color(GREEN))),
                    Some(Err(e)) => drop(ui.label(RichText::new(e).color(RED))),
                    None => {}
                }
            });
            let mut forget = None;
            egui::CollapsingHeader::new(tr!("Servidores conhecidos", "Known servers")).id_salt("known-hosts").show(ui, |ui| {
                let hosts = self.vault.as_ref().map(|v| v.data.known_hosts.as_slice()).unwrap_or_default();
                if hosts.is_empty() {
                    ui.label(RichText::new(tr!("Nenhum ainda.", "None yet.")).color(weak(ui)));
                }
                for (i, h) in hosts.iter().enumerate() {
                    ui.horizontal(|ui| {
                        if theme::icon_button(ui, icon::TRASH, Some(RED), tr!("Esquecer a identidade deste servidor", "Forget this server's identity")).clicked() {
                            forget = Some(i);
                        }
                        ui.label(format!("{}:{}", h.host, h.port));
                    });
                }
            });
            if let (Some(i), Some(v)) = (forget, &mut self.vault) {
                v.data.known_hosts.remove(i);
                self.save_soon();
            }
            if let Some(v) = &self.vault {
                ui.label(RichText::new(trf!("Arquivo do cofre: {}", "Vault file: {}", v.path().display())).small().color(weak(ui)));
            }
        });
        if self.settings != before {
            self.save_soon();
        }
        buttons(ui, |ui| {
            if primary(ui, tr!("Fechar", "Close"), true).clicked() {
                then = Then::Close;
            }
        });
        then
    }

    fn change_password(&mut self, current: &str, new: &str, again: &str) -> Result<(), String> {
        let v = self.vault.as_mut().ok_or(tr!("O cofre está bloqueado.", "The vault is locked."))?;
        if !v.check_password(current) {
            return Err(tr!("A senha atual não confere.", "The current password doesn't match.").into());
        }
        if !vault::password_ok(new) {
            return Err(tr!("Use pelo menos 8 caracteres e 3 tipos: minúsculas, maiúsculas, números, símbolos.", "Use at least 8 characters and 3 kinds: lowercase, uppercase, numbers, symbols.").into());
        }
        if new != again {
            return Err(tr!("As duas senhas novas não são iguais.", "The two new passwords don't match.").into());
        }
        v.change_password(new).map_err(|e| e.to_string())
    }
}

/// Which Linux of the WSL, and who signs in to it.
fn wsl_fields(ui: &mut Ui, e: &mut Editor, wide: f32) {
    let distros = e.distros.get_or_insert_with(|| {
        // Windows takes a moment to answer: asked once, away from the screen.
        let (list, ctx) = (Arc::new(OnceLock::new()), ui.ctx().clone());
        let answer = list.clone();
        std::thread::spawn(move || {
            answer.set(crate::local::distros()).ok();
            ctx.request_repaint();
        });
        list
    });
    let found = distros.get();
    ui.label("Linux");
    let default = tr!("O padrão do WSL", "The WSL's default");
    let current = if e.b.distro.is_empty() { default.to_owned() } else { e.b.distro.clone() };
    egui::ComboBox::from_id_salt("distro").width(wide - 8.0).truncate().selected_text(current).show_ui(ui, |ui| {
        ui.selectable_value(&mut e.b.distro, String::new(), default);
        for name in found.into_iter().flatten() {
            ui.selectable_value(&mut e.b.distro, name.clone(), name);
        }
        let text = match found {
            None => tr!("Procurando…", "Looking…"),
            Some(names) if names.is_empty() => tr!("Nenhum Linux encontrado no WSL", "No Linux found in the WSL"),
            Some(_) => return,
        };
        ui.label(RichText::new(text).color(weak(ui)));
    });
    ui.end_row();
    ui.label(tr!("Usuário", "User"));
    let hint = tr!("se vazio, o usuário padrão desse Linux", "if empty, that Linux's default user");
    ui.add(TextEdit::singleline(&mut e.b.user).hint_text(hint).desired_width(wide));
    ui.end_row();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changing_the_type_leaves_no_server_behind() {
        let server = Bookmark {
            id: 7, name: "Site".into(), host: "a".into(), user: "ana".into(), password: "segredo".into(), key_text: "K".into(),
            passphrase: "frase".into(), jump: Some(2), command: "ls".into(), distro: "Ubuntu".into(), port: 22, ..Default::default()
        };
        assert_eq!(Editor::new(server.clone()).check().unwrap().distro, "", "an SSH session has no Linux of the WSL");
        for (kind, user, distro) in [(Kind::Wsl, "ana", "Ubuntu"), (Kind::Terminal, "", "")] {
            let kept = Editor::new(Bookmark { kind, ..server.clone() }).check().unwrap();
            let (name, command) = ("Site".into(), "ls".into());
            let wanted = Bookmark { id: 7, kind, name, command, port: 22, user: user.into(), distro: distro.into(), ..Default::default() };
            assert_eq!(kept, wanted);
        }
        assert!(Editor::new(Bookmark { kind: Kind::Wsl, user: "-x".into(), ..Default::default() }).check().is_err());
    }
}
