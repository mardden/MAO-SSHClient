//! Every question the program asks. One shows at a time; the others wait in line.

use std::path::PathBuf;

use eframe::egui::{self, Id, Key, RichText, TextEdit, Ui};
use egui_phosphor::regular as icon;

use crate::app::{Action, App, SHORTCUTS};
use crate::company::{self, Method};
use crate::record;
use crate::session::Message;
use crate::sftp::{self, Conflict, Overwrite, RemotePath, SftpCommand};
use crate::ssh::{HostAnswer, HostQuestion, SecretQuestion};
use crate::term::Input;
use crate::theme::{self, primary, secondary, weak, ACCENT, GREEN, RED, YELLOW};
use crate::vault::{self, AuthKind, Bookmark};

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
}

#[derive(Default)]
pub struct PasswordChange {
    current: String,
    new: String,
    again: String,
    result: Option<Result<(), String>>,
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
}

impl Editor {
    pub fn new(b: Bookmark) -> Self {
        Self { port: b.port.to_string(), b, from_tab: None, error: String::new(), show_password: false }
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
                self.error = "Essa é a chave pública. Escolha o arquivo da chave privada (sem “.pub”).".into();
            }
            Err(e) => self.error = format!("Esse arquivo não parece ser uma chave privada: {e}"),
        }
    }

    fn check(&mut self) -> Result<Bookmark, String> {
        let mut b = self.b.clone();
        b.host = b.host.trim().to_owned();
        b.name = b.name.trim().to_owned();
        b.user = b.user.trim().to_owned();
        b.folder = b.folder.split('/').map(str::trim).filter(|s| !s.is_empty()).collect::<Vec<_>>().join("/");
        if b.host.is_empty() {
            return Err("Preencha o servidor: um nome ou endereço IP.".into());
        }
        if b.host.contains(char::is_whitespace) {
            return Err("O endereço do servidor não pode ter espaços.".into());
        }
        b.port = self
            .port
            .trim()
            .parse::<u16>()
            .ok()
            .filter(|p| *p > 0)
            .ok_or("A porta é um número de 1 a 65535 (o normal é 22).")?;
        if b.auth == AuthKind::Key && b.key_text.is_empty() {
            return Err("Escolha uma chave do cofre ou um arquivo de chave privada.".into());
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
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), add);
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
                title(ui, icon::VAULT, ACCENT, "Importar um cofre");
                ui.label("As sessões, senhas e chaves do arquivo entram neste cofre. A sua senha mestra e os seus ajustes não mudam.");
                ui.add(egui::Label::new(RichText::new(f.from.display().to_string()).small().color(weak(ui))).truncate());
                ui.add_space(4.0);
                let edit = TextEdit::singleline(&mut *f.password)
                    .password(true)
                    .hint_text("Senha mestra do cofre do arquivo")
                    .desired_width(f32::INFINITY);
                let r = ui.add(edit);
                if fresh {
                    r.request_focus();
                }
                ui.checkbox(&mut f.replace, "Se a sessão já existir aqui, trocar pela do arquivo");
                if !f.error.is_empty() {
                    ui.label(RichText::new(&f.error).color(RED));
                }
                buttons(ui, |ui| {
                    if primary(ui, "Importar", true).clicked() || enter {
                        match self.import_vault(&f.from, &f.password, f.replace) {
                            Ok(text) => {
                                self.say(text);
                                then = Then::Close;
                            }
                            Err(why) => f.error = why,
                        }
                    }
                    if secondary(ui, "Cancelar").clicked() {
                        then = Then::Close;
                    }
                });
            }
            Dialog::Company(f) => return self.company_dialog(ui, f, fresh),
            Dialog::Host(_, q) => {
                let mut answer = None;
                let place = if q.port == 22 { q.host.clone() } else { format!("{}:{}", q.host, q.port) };
                if let Some(previous) = &q.previous {
                    title(ui, icon::SHIELD_WARNING, RED, "A identidade do servidor mudou");
                    ui.label(format!(
                        "{place} não é mais o mesmo de antes. Pode ter sido reinstalado, ou alguém pode estar se \
                         passando por ele para roubar a sua senha. Só continue se souber o motivo."
                    ));
                    ui.add_space(4.0);
                    ui.label(RichText::new("Identidade que estava guardada").small().color(weak(ui)));
                    ui.label(RichText::new(previous).monospace().size(12.0));
                } else {
                    title(ui, icon::SHIELD_CHECK, YELLOW, "Primeira vez neste servidor");
                    ui.label(format!(
                        "Ainda não conhecemos {place}. Se puder, confira com o responsável se a identidade abaixo é a dele."
                    ));
                    ui.add_space(4.0);
                }
                ui.label(RichText::new(format!("Identidade apresentada ({})", q.algorithm)).small().color(weak(ui)));
                ui.add(egui::Label::new(RichText::new(&q.fingerprint).monospace().size(12.0)).selectable(true));
                let changed = q.previous.is_some();
                buttons(ui, |ui| {
                    if changed {
                        // The safe answer is the highlighted one.
                        if primary(ui, "Não conectar", true).clicked() {
                            answer = Some(HostAnswer::Refuse);
                        }
                        if secondary(ui, "Aceitar a nova identidade").clicked() {
                            answer = Some(HostAnswer::Always);
                        }
                    } else {
                        if primary(ui, "Confiar e conectar", true).clicked() {
                            answer = Some(HostAnswer::Always);
                        }
                        if secondary(ui, "Só desta vez").clicked() {
                            answer = Some(HostAnswer::Once);
                        }
                        if secondary(ui, "Cancelar").clicked() {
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
                    if primary(ui, "Continuar", true).clicked() || enter {
                        let (sender, _) = tokio::sync::oneshot::channel();
                        std::mem::replace(&mut q.answer, sender).send(Some(std::mem::take(values))).ok();
                        then = Then::Close;
                    }
                    if secondary(ui, "Cancelar").clicked() {
                        then = Then::Close;
                    }
                });
            }
            Dialog::SavePassword(tab, password, name) => {
                let Some(b) = self.tab(*tab).map(|t| t.bookmark.clone()) else { return Then::Close };
                title(ui, icon::VAULT, ACCENT, "Guardar no cofre?");
                ui.label(if b.id == 0 {
                    format!("A conexão {} e a senha ficam guardadas, criptografadas, para a próxima vez.", b.address())
                } else {
                    format!("Da próxima vez, {} entra sem perguntar a senha.", b.title())
                });
                let mut enter = false;
                if b.name.trim().is_empty() {
                    ui.add_space(4.0);
                    ui.label("Nome da sessão");
                    let hint = format!("ex.: Servidor do site (vazio mostra {})", b.title());
                    let r = ui.add(TextEdit::singleline(name).hint_text(hint).desired_width(f32::INFINITY));
                    enter = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                }
                buttons(ui, |ui| {
                    if primary(ui, "Guardar", true).clicked() || enter {
                        if let Some(v) = &mut self.vault {
                            let mut saved = v.bookmark(b.id).cloned().unwrap_or(b);
                            saved.auth = AuthKind::Password;
                            saved.password = std::mem::take(password);
                            if saved.name.trim().is_empty() {
                                saved.name = name.trim().to_owned();
                            }
                            saved.id = v.put(saved.clone());
                            if let Some(t) = self.tabs.iter_mut().find(|t| t.id == *tab) {
                                t.bookmark = saved;
                                t.name = None;
                            }
                        }
                        self.save_vault();
                        then = Then::Close;
                    }
                    if secondary(ui, "Agora não").clicked() {
                        then = Then::Close;
                    }
                });
            }
            Dialog::Conflict(_, c) => {
                title(ui, icon::FILES, YELLOW, "Esse arquivo já existe");
                ui.label(format!("“{}” já existe no destino. O que fazer?", c.name));
                let mut answer = None;
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if primary(ui, "Substituir", true).clicked() {
                        answer = Some(Overwrite::Yes);
                    }
                    if secondary(ui, "Pular").clicked() {
                        answer = Some(Overwrite::Skip);
                    }
                    if secondary(ui, "Substituir todos").clicked() {
                        answer = Some(Overwrite::YesToAll);
                    }
                    if secondary(ui, "Pular todos").clicked() {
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
                let count = self.tabs.iter().filter(|t| t.multi && t.connected()).count();
                title(ui, icon::CLIPBOARD_TEXT, YELLOW, "Colar várias linhas?");
                let place = if self.multi { format!("{count} terminais") } else { "o terminal".into() };
                let s = if lines == 1 { "linha" } else { "linhas" };
                ui.label(format!("{lines} {s} para {place}. Cada linha pode ser executada na hora."));
                egui::ScrollArea::both().max_height(180.0).show(ui, |ui| {
                    let preview: String = text.chars().take(4000).collect();
                    ui.label(RichText::new(preview).monospace().size(12.0));
                });
                buttons(ui, |ui| {
                    if primary(ui, "Colar", true).clicked() || (enter && !fresh) {
                        self.deliver(&Input::Paste(std::mem::take(text)));
                        then = Then::Close;
                    }
                    if secondary(ui, "Cancelar").clicked() {
                        then = Then::Close;
                    }
                });
            }
            Dialog::Name(tab, kind, name) => {
                let (heading, button) = match kind {
                    NameKind::Tab | NameKind::Saved(_) => ("Nome da sessão", "Salvar"),
                    NameKind::Folder => ("Nova pasta", "Criar"),
                    NameKind::File => ("Novo arquivo", "Criar"),
                    NameKind::Rename(_) => ("Renomear", "Renomear"),
                };
                title(ui, icon::PENCIL_SIMPLE, ACCENT, heading);
                let r = ui.add(TextEdit::singleline(name).hint_text("Nome").desired_width(f32::INFINITY));
                if fresh {
                    r.request_focus();
                }
                let clean = name.trim().to_owned();
                let is_tab = matches!(kind, NameKind::Tab | NameKind::Saved(_));
                if is_tab {
                    let text = "Aparece na aba e na lista de sessões. Deixe vazio para mostrar o endereço.";
                    ui.label(RichText::new(text).small().color(weak(ui)));
                }
                let good = is_tab || !(clean.is_empty() || clean.contains('/') || clean == "." || clean == "..");
                if !good && !clean.is_empty() {
                    ui.label(RichText::new("Esse nome não pode ser usado.").color(RED));
                }
                buttons(ui, |ui| {
                    if primary(ui, button, good).clicked() || (enter && good) {
                        let saved = match kind {
                            NameKind::Saved(id) => Some(*id),
                            NameKind::Tab => self.tab(*tab).filter(|t| t.bookmark.company.is_none()).map(|t| t.bookmark.id).filter(|id| *id != 0),
                            _ => None,
                        };
                        if let Some(id) = saved {
                            self.name_session(id, &clean);
                        } else if let Some(t) = self.tab_mut(*tab) {
                            let new = t.files.full_path(clean.as_bytes());
                            match (&kind, new) {
                                // Not in the vault: the name lasts while the tab is open.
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
                    if secondary(ui, "Cancelar").clicked() {
                        then = Then::Close;
                    }
                });
            }
            Dialog::Delete(tab, files) => {
                title(ui, icon::TRASH, RED, "Apagar do servidor?");
                let what = match files.as_slice() {
                    [one] => format!("“{}”", sftp::file_name(one)),
                    many => format!("{} itens", many.len()),
                };
                ui.label(format!("{what} será apagado de vez, com tudo o que houver dentro. Não há lixeira no servidor."));
                buttons(ui, |ui| {
                    if primary(ui, "Apagar", true).clicked() {
                        if let Some(t) = self.tab(*tab) {
                            t.sftp(SftpCommand::Delete(std::mem::take(files)));
                        }
                        then = Then::Close;
                    }
                    if secondary(ui, "Cancelar").clicked() {
                        then = Then::Close;
                    }
                });
            }
            Dialog::RemoveBookmark(id) => {
                let name = self.vault.as_ref().and_then(|v| v.bookmark(*id)).map(|b| b.title()).unwrap_or_default();
                title(ui, icon::TRASH, RED, "Apagar esta conexão?");
                ui.label(format!("“{name}” sai do cofre junto com a senha e a chave guardadas nela."));
                buttons(ui, |ui| {
                    if primary(ui, "Apagar", true).clicked() {
                        if let Some(v) = &mut self.vault {
                            v.remove(*id);
                        }
                        self.save_vault();
                        then = Then::Close;
                    }
                    if secondary(ui, "Cancelar").clicked() {
                        then = Then::Close;
                    }
                });
            }
            Dialog::Edited(tab, remote, local) => {
                title(ui, icon::UPLOAD_SIMPLE, ACCENT, "Enviar as alterações?");
                ui.label(format!("Você alterou “{}”. Enviar a nova versão para o servidor?", sftp::file_name(remote)));
                buttons(ui, |ui| {
                    if primary(ui, "Enviar", true).clicked() {
                        if let Some(t) = self.tab(*tab) {
                            t.sftp(SftpCommand::Replace { file: local.clone(), to: remote.clone() });
                        }
                        then = Then::Close;
                    }
                    if secondary(ui, "Agora não").clicked() {
                        then = Then::Close;
                    }
                });
            }
            Dialog::CloseBusy(tab) => {
                title(ui, icon::WARNING, YELLOW, "Há uma transferência em andamento");
                ui.label("Fechar esta aba cancela a transferência.");
                buttons(ui, |ui| {
                    if primary(ui, "Continuar transferindo", true).clicked() {
                        then = Then::Close;
                    }
                    if secondary(ui, "Fechar assim mesmo").clicked() {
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
                title(ui, icon::WARNING, YELLOW, "Sair do programa?");
                let s = if *open == 1 { "Há uma conexão aberta" } else { "Há conexões abertas" };
                ui.label(format!("{s} ({open}). Sair encerra tudo o que estiver rodando nelas."));
                buttons(ui, |ui| {
                    if primary(ui, "Sair", true).clicked() {
                        self.leave(ui.ctx());
                        then = Then::Close;
                    }
                    if secondary(ui, "Ficar").clicked() {
                        then = Then::Close;
                    }
                });
            }
            Dialog::Help => {
                title(ui, icon::KEYBOARD, ACCENT, "Atalhos de teclado");
                egui::Grid::new("keys").num_columns(2).spacing([24.0, 6.0]).striped(true).show(ui, |ui| {
                    for (what, keys) in SHORTCUTS {
                        ui.label(*what);
                        ui.label(RichText::new(*keys).monospace().size(12.0));
                        ui.end_row();
                    }
                });
                let tip = "Selecionar no terminal já copia; o botão direito cola. Arraste arquivos para a janela para enviá-los.";
                ui.label(RichText::new(tip).color(weak(ui)));
                buttons(ui, |ui| {
                    if primary(ui, "Fechar", true).clicked() || (enter && !fresh) {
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
        title(ui, icon::PLUGS_CONNECTED, ACCENT, if e.b.id == 0 { "Nova sessão SSH" } else { "Editar a sessão" });
        let (folders, others) = match &self.vault {
            Some(v) => {
                let mut f: Vec<String> = v.data.bookmarks.iter().map(|b| b.folder.clone()).filter(|f| !f.is_empty()).collect();
                f.sort();
                f.dedup();
                let o: Vec<(u64, String)> =
                    v.data.bookmarks.iter().filter(|b| b.id != e.b.id).map(|b| (b.id, b.title())).collect();
                (f, o)
            }
            None => Default::default(),
        };
        let wide = 330.0;
        egui::Grid::new("editor").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
            ui.label("Nome da sessão");
            let r = ui.add(TextEdit::singleline(&mut e.b.name).hint_text("ex.: Servidor do site").desired_width(wide));
            if fresh {
                r.request_focus();
            }
            ui.end_row();
            ui.label("Servidor *");
            ui.horizontal(|ui| {
                ui.add(TextEdit::singleline(&mut e.b.host).hint_text("endereço ou IP").desired_width(210.0));
                ui.label("Porta");
                ui.add(TextEdit::singleline(&mut e.port).desired_width(58.0));
            });
            ui.end_row();
            ui.label("Usuário");
            ui.add(TextEdit::singleline(&mut e.b.user).hint_text("se vazio, pergunta ao conectar").desired_width(wide));
            ui.end_row();
            ui.label("Entrar com");
            ui.horizontal(|ui| {
                ui.radio_value(&mut e.b.auth, AuthKind::Password, "Senha");
                ui.radio_value(&mut e.b.auth, AuthKind::Key, "Chave privada");
                ui.radio_value(&mut e.b.auth, AuthKind::Ask, "Perguntar sempre");
            });
            ui.end_row();
            match e.b.auth {
                AuthKind::Password => {
                    ui.label("Senha");
                    ui.horizontal(|ui| {
                        let edit = TextEdit::singleline(&mut e.b.password)
                            .password(!e.show_password)
                            .hint_text("se vazia, pergunta ao conectar")
                            .desired_width(wide - 32.0);
                        ui.add(edit);
                        let eye = if e.show_password { icon::EYE_SLASH } else { icon::EYE };
                        if theme::icon_button(ui, eye, None, "Mostrar a senha").clicked() {
                            e.show_password = !e.show_password;
                        }
                    });
                    ui.end_row();
                }
                AuthKind::Key => {
                    ui.label("Chave");
                    ui.horizontal(|ui| {
                        // From the vault, called by its session's name, or from a file.
                        let keys = self.vault.as_ref().map(|v| v.keys()).unwrap_or_default();
                        let current = if e.b.key_text.is_empty() {
                            "Escolher do cofre".to_owned()
                        } else {
                            let known = self.vault.as_ref().and_then(|v| v.key_name(&e.b.key_text));
                            known.unwrap_or_else(|| e.b.key_name.clone())
                        };
                        let mut chosen = None;
                        egui::ComboBox::from_id_salt("key").width(170.0).truncate().selected_text(&current).show_ui(ui, |ui| {
                            if keys.is_empty() {
                                ui.label(RichText::new("Nenhuma chave no cofre ainda").color(weak(ui)));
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
                        if ui.button(format!("{}  Usar arquivo…", icon::FILE)).clicked() {
                            let file = rfd::AsyncFileDialog::new().set_title("Arquivo da chave privada").pick_file();
                            self.pick(ui.ctx(), async move {
                                let file = file.await?;
                                let name = file.file_name();
                                let size = std::fs::metadata(file.path()).map(|m| m.len()).unwrap_or(0);
                                if size > 256 * 1024 {
                                    return Some(Message::Error("Esse arquivo é grande demais para ser uma chave.".into()));
                                }
                                Some(match std::fs::read_to_string(file.path()) {
                                    Ok(text) => Message::KeyPicked { name, text },
                                    Err(_) => Message::Error("Esse arquivo não parece ser uma chave privada.".into()),
                                })
                            });
                        }
                        if !e.b.key_text.is_empty() {
                            ui.label(RichText::new(icon::CHECK_CIRCLE).color(GREEN));
                        }
                    });
                    ui.end_row();
                    ui.label("Frase da chave");
                    let edit = TextEdit::singleline(&mut e.b.passphrase)
                        .password(true)
                        .hint_text("só se a chave tiver uma")
                        .desired_width(wide);
                    ui.add(edit);
                    ui.end_row();
                }
                AuthKind::Ask => {}
            }
            ui.label("Pasta");
            ui.horizontal(|ui| {
                ui.add(TextEdit::singleline(&mut e.b.folder).hint_text("ex.: Clientes/Produção").desired_width(wide - 32.0));
                ui.menu_button(icon::CARET_DOWN, |ui| {
                    if folders.is_empty() {
                        ui.label(RichText::new("Nenhuma pasta ainda").color(weak(ui)));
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
        egui::CollapsingHeader::new("Mais opções").default_open(e.b.jump.is_some() || !e.b.command.is_empty()).show(ui, |ui| {
            egui::Grid::new("editor-more").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                ui.label("Servidor de salto");
                let current = others.iter().find(|o| Some(o.0) == e.b.jump).map_or("nenhum", |o| o.1.as_str());
                egui::ComboBox::from_id_salt("jump").width(300.0).selected_text(current).show_ui(ui, |ui| {
                    ui.selectable_value(&mut e.b.jump, None, "nenhum");
                    for (id, name) in &others {
                        ui.selectable_value(&mut e.b.jump, Some(*id), name);
                    }
                });
                ui.end_row();
                ui.label("Ao entrar, executar");
                ui.add(TextEdit::singleline(&mut e.b.command).hint_text("um comando, opcional").desired_width(300.0));
                ui.end_row();
                ui.label("Pasta inicial");
                ui.add(TextEdit::singleline(&mut e.b.remote_dir).hint_text("do navegador de arquivos").desired_width(300.0));
                ui.end_row();
                ui.label("Anotações");
                ui.add(TextEdit::multiline(&mut e.b.notes).desired_rows(2).desired_width(300.0));
                ui.end_row();
            });
        });
        if !e.error.is_empty() {
            ui.label(RichText::new(&e.error).color(RED));
        }
        buttons(ui, |ui| {
            // A session saved from its own tab is already connected.
            let connect = e.from_tab.is_none() && primary(ui, "Salvar e conectar", true).clicked();
            let save = if e.from_tab.is_some() { primary(ui, "Salvar", true) } else { secondary(ui, "Salvar") }.clicked();
            if secondary(ui, "Cancelar").clicked() {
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

    fn company_dialog(&mut self, ui: &mut Ui, f: &mut CompanyForm, fresh: bool) -> Then {
        ui.set_width(480.0);
        let mut then = Then::Stay;
        let enter = ui.input(|i| i.key_pressed(Key::Enter));
        title(ui, icon::VAULT, ACCENT, "Vault da empresa");
        if let Some(session) = &self.company.session {
            ui.label(format!("Você entrou como {} em {}.", session.who(), f.c.address));
            ui.label(RichText::new("Os servidores liberados para você aparecem na lista de sessões.").color(weak(ui)));
            buttons(ui, |ui| {
                if primary(ui, "Fechar", true).clicked() {
                    then = Then::Close;
                }
                if secondary(ui, "Sair do Vault").clicked() {
                    self.actions.push(Action::CompanyLeave);
                    then = Then::Close;
                }
            });
            return then;
        }
        let text = "Entre com a sua conta para ver os servidores liberados para você. O Vault assina cada acesso \
                    por alguns minutos: nenhuma chave de servidor passa por aqui.";
        ui.label(RichText::new(text).color(weak(ui)));
        ui.add_space(6.0);
        let busy = self.company.busy;
        let wide = 330.0;
        ui.add_enabled_ui(!busy, |ui| {
            egui::Grid::new("company").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                ui.label("Endereço *");
                let r = ui.add(TextEdit::singleline(&mut f.c.address).hint_text("https://vault.empresa:8200").desired_width(wide));
                if fresh && !f.known {
                    r.request_focus();
                }
                ui.end_row();
                ui.label("Entrar com");
                egui::ComboBox::from_id_salt("company-method").width(wide).selected_text(f.c.method.label()).show_ui(ui, |ui| {
                    for (method, label) in Method::ALL {
                        ui.selectable_value(&mut f.c.method, method, label);
                    }
                });
                ui.end_row();
                if matches!(f.c.method, Method::Userpass | Method::Ldap) {
                    ui.label("Usuário *");
                    ui.add(TextEdit::singleline(&mut f.c.user).desired_width(wide));
                    ui.end_row();
                }
                if f.c.method == Method::Oidc {
                    ui.label("");
                    ui.label(RichText::new("A página de entrada da empresa abre no navegador.").color(weak(ui)));
                } else {
                    ui.label(if f.c.method == Method::Token { "Token *" } else { "Senha *" });
                    let edit = TextEdit::singleline(&mut *f.secret).password(true).hint_text("não é guardado no computador").desired_width(wide);
                    let r = ui.add(edit);
                    if fresh && f.known {
                        r.request_focus();
                    }
                }
                ui.end_row();
            });
            if f.c.address.trim().to_lowercase().starts_with("http://") {
                let text = format!("{}  Sem https, a sua senha passa pela rede sem proteção.", icon::WARNING);
                ui.label(RichText::new(text).color(YELLOW));
            }
            ui.add_space(4.0);
            egui::CollapsingHeader::new("Configuração (peça ao administrador do Vault)").default_open(!f.known).show(ui, |ui| {
                egui::Grid::new("company-more").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                    let usual = company::Config::default();
                    let login = f.c.method.usual_mount();
                    let mut row = |label: &str, value: &mut String, hint: &str| {
                        ui.label(label);
                        ui.add(TextEdit::singleline(value).hint_text(hint).desired_width(270.0));
                        ui.end_row();
                    };
                    row("Lista de servidores", &mut f.c.servers, &usual.servers);
                    row("Assinatura SSH", &mut f.c.ssh_mount, &usual.ssh_mount);
                    row("Função que assina", &mut f.c.ssh_role, &usual.ssh_role);
                    if f.c.method != Method::Token {
                        row("Caminho do login", &mut f.c.mount, login);
                    }
                    if f.c.method == Method::Oidc {
                        row("Função do login", &mut f.c.oidc_role, "vazio usa a padrão");
                    }
                    row("Namespace", &mut f.c.namespace, "só no Vault Enterprise");
                    ui.label("Certificado");
                    ui.horizontal(|ui| {
                        if ui.button(format!("{}  Escolher arquivo…", icon::FILE)).clicked() {
                            let file = rfd::AsyncFileDialog::new().set_title("Certificado da empresa (PEM)").pick_file();
                            self.pick(ui.ctx(), async move {
                                let file = file.await?;
                                let small = std::fs::metadata(file.path()).is_ok_and(|m| m.len() <= 1024 * 1024);
                                let text = std::fs::read_to_string(file.path()).ok().filter(|_| small);
                                Some(Message::CaPicked(text.unwrap_or_default()))
                            });
                        }
                        if f.c.ca.is_empty() {
                            ui.label(RichText::new("o deste computador").color(weak(ui)));
                        } else {
                            ui.label(RichText::new(icon::CHECK_CIRCLE).color(GREEN));
                            if theme::icon_button(ui, icon::X, None, "Usar os certificados deste computador").clicked() {
                                f.c.ca.clear();
                            }
                        }
                    });
                    ui.end_row();
                    if f.known {
                        ui.label("");
                        if ui.button("Esquecer este Vault").clicked() {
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
            if (primary(ui, "Entrar", !busy).clicked() || enter) && !busy {
                f.error.clear();
                match f.c.check() {
                    Ok(_) if f.c.method != Method::Oidc && f.secret.is_empty() => {
                        f.error = if f.c.method == Method::Token { "Cole o token." } else { "Digite a senha." }.into();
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
            if secondary(ui, "Cancelar").clicked() {
                then = Then::Close;
            }
            if busy {
                let text = if f.c.method == Method::Oidc { "Esperando o navegador…" } else { "Entrando…" };
                ui.label(text);
                ui.spinner();
            }
        });
        then
    }

    fn settings_dialog(&mut self, ui: &mut Ui, change: &mut PasswordChange) -> Then {
        ui.set_width(480.0);
        let mut then = Then::Stay;
        title(ui, icon::GEAR_SIX, ACCENT, "Ajustes");
        let before = self.settings.clone();
        egui::ScrollArea::vertical().max_height((ui.ctx().content_rect().height() - 190.0).max(200.0)).show(ui, |ui| {
            ui.set_width(470.0);
            let s = &mut self.settings;
            ui.strong("Terminal");
            ui.horizontal(|ui| {
                ui.label("Tamanho da letra");
                ui.add(egui::DragValue::new(&mut s.font_size).range(6.0..=120.0).speed(0.2).fixed_decimals(0));
                ui.label("Linhas guardadas");
                ui.add(egui::DragValue::new(&mut s.scrollback).range(60..=360_000).speed(500.0));
            });
            ui.checkbox(&mut s.copy_on_select, "Copiar ao selecionar com o mouse");
            ui.checkbox(&mut s.right_click_paste, "Colar com o botão direito ou do meio");
            ui.checkbox(&mut s.ctrl_v_pastes, "Ctrl+V também cola");
            ui.checkbox(&mut s.confirm_multiline_paste, "Perguntar antes de colar várias linhas");
            ui.add_space(6.0);
            ui.strong("Conexão e arquivos");
            ui.checkbox(&mut s.keepalive, "Manter a conexão viva (um sinal a cada 60 segundos)");
            ui.checkbox(&mut s.keep_dates, "Manter a data dos arquivos ao transferir");
            ui.checkbox(&mut s.show_hidden, "Mostrar arquivos ocultos");
            ui.add_space(6.0);
            ui.strong("Saída das sessões");
            ui.checkbox(&mut s.record, "Salvar em arquivo a saída de cada sessão");
            let mut act = None;
            ui.add_enabled_ui(s.record, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Pasta");
                    let usual = record::usual_folder().display().to_string();
                    ui.add(TextEdit::singleline(&mut s.record_folder).hint_text(usual).desired_width(270.0));
                    if ui.button("Escolher…").clicked() {
                        act = Some(Folder::Pick);
                    }
                    if theme::icon_button(ui, icon::FOLDER_OPEN, None, "Abrir a pasta").clicked() {
                        act = Some(Folder::Show);
                    }
                });
                let place = record::folder(&s.record_folder);
                if place.is_none() {
                    let text = format!("Essa pasta não vale neste computador; será usada {}.", record::usual_folder().display());
                    ui.label(RichText::new(text).small().color(YELLOW));
                }
                let text = "Um arquivo por sessão, como Servidor-20261231-235959.log. É texto comum, sem criptografia: \
                            tudo o que aparece no terminal fica legível nele.";
                ui.label(RichText::new(text).small().color(weak(ui)));
            });
            let folder = record::folder(&s.record_folder).unwrap_or_else(record::usual_folder);
            match act {
                Some(Folder::Pick) => {
                    let mut dialog = rfd::AsyncFileDialog::new().set_title("Salvar a saída das sessões em qual pasta?");
                    if folder.is_dir() {
                        dialog = dialog.set_directory(&folder);
                    }
                    let picked = dialog.pick_folder();
                    self.pick(ui.ctx(), async move { picked.await.map(|f| Message::RecordFolder(f.path().to_owned())) });
                }
                Some(Folder::Show) => {
                    let opened = std::fs::create_dir_all(&folder).and_then(|()| open::that_detached(&folder));
                    if let Err(e) = opened {
                        self.say(format!("Não foi possível abrir a pasta: {e}"));
                    }
                }
                None => {}
            }
            let s = &mut self.settings;
            ui.add_space(6.0);
            ui.strong("Cofre");
            ui.horizontal(|ui| {
                ui.label("Bloquear sozinho depois de");
                ui.add(egui::DragValue::new(&mut s.lock_minutes).range(0..=240));
                ui.label(if s.lock_minutes == 0 { "minutos (desligado)" } else { "minutos sem uso" });
            });
            ui.horizontal(|ui| {
                if ui.button(format!("{}  Exportar o cofre…", icon::EXPORT)).clicked() {
                    let name = format!("mao-sshclient-cofre-{}.json", chrono::Local::now().format("%Y%m%d"));
                    let file = rfd::AsyncFileDialog::new()
                        .set_title("Exportar o cofre")
                        .add_filter("Cofre", &["json"])
                        .set_file_name(name)
                        .save_file();
                    self.pick(ui.ctx(), async move { file.await.map(|f| Message::VaultExport(f.path().to_owned())) });
                }
                if ui.button(format!("{}  Importar um cofre…", icon::DOWNLOAD_SIMPLE)).clicked() {
                    self.pick_vault(ui.ctx());
                }
            });
            ui.label(RichText::new("O arquivo exportado continua criptografado e abre com a senha mestra de agora.").small().color(weak(ui)));
            ui.collapsing("Trocar a senha mestra", |ui| {
                for (value, hint) in [
                    (&mut change.current, "Senha atual"),
                    (&mut change.new, "Nova senha"),
                    (&mut change.again, "Repita a nova senha"),
                ] {
                    ui.add(TextEdit::singleline(value).password(true).hint_text(hint).desired_width(280.0));
                }
                if ui.button("Trocar").clicked() {
                    change.result = Some(self.change_password(&change.current, &change.new, &change.again));
                    if matches!(change.result, Some(Ok(()))) {
                        (change.current, change.new, change.again) = Default::default();
                    }
                }
                match &change.result {
                    Some(Ok(())) => drop(ui.label(RichText::new("Senha trocada.").color(GREEN))),
                    Some(Err(e)) => drop(ui.label(RichText::new(e).color(RED))),
                    None => {}
                }
            });
            let mut forget = None;
            ui.collapsing("Servidores conhecidos", |ui| {
                let hosts = self.vault.as_ref().map(|v| v.data.known_hosts.as_slice()).unwrap_or_default();
                if hosts.is_empty() {
                    ui.label(RichText::new("Nenhum ainda.").color(weak(ui)));
                }
                for (i, h) in hosts.iter().enumerate() {
                    ui.horizontal(|ui| {
                        if theme::icon_button(ui, icon::TRASH, Some(RED), "Esquecer a identidade deste servidor").clicked() {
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
                ui.label(RichText::new(format!("Arquivo do cofre: {}", v.path().display())).small().color(weak(ui)));
            }
        });
        if self.settings != before {
            self.save_soon();
        }
        buttons(ui, |ui| {
            if primary(ui, "Fechar", true).clicked() {
                then = Then::Close;
            }
        });
        then
    }

    fn change_password(&mut self, current: &str, new: &str, again: &str) -> Result<(), String> {
        let v = self.vault.as_mut().ok_or("O cofre está bloqueado.")?;
        if !v.check_password(current) {
            return Err("A senha atual não confere.".into());
        }
        if !vault::password_ok(new) {
            return Err("Use pelo menos 8 caracteres e 3 tipos: minúsculas, maiúsculas, números, símbolos.".into());
        }
        if new != again {
            return Err("As duas senhas novas não são iguais.".into());
        }
        v.change_password(new).map_err(|e| e.to_string())
    }
}
