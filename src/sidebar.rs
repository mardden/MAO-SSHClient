//! The left side: saved connections, and the file browser of the active connection.

use std::collections::BTreeSet;
use std::sync::atomic::Ordering;

use eframe::egui::{self, Align2, Color32, FontId, Id, Key, Rect, RichText, Sense, Ui, Vec2};
use egui_phosphor::regular as icon;

use crate::app::{Action, App, Company, Side};
use crate::dialogs::{sentence, Dialog, NameKind};
use crate::session::{Files, Message, SortBy};
use crate::sftp::{self, SftpCommand, Transfer, TransferState};
use crate::ssh::Command;
use crate::theme::{self, icon_button, weak, ACCENT, BLUE, GREEN, RED, YELLOW};
use crate::vault::{Bookmark, Kind};

const ROW: f32 = 22.0;
/// The original's column widths: name, size, modified, owner, group, access. A function, so the
/// headings follow the language in use.
fn columns() -> [(&'static str, f32); 6] {
    [
        (tr!("Nome", "Name"), 200.0),
        (tr!("Tamanho", "Size"), 74.0),
        (tr!("Modificado", "Modified"), 116.0),
        (tr!("Dono", "Owner"), 60.0),
        (tr!("Grupo", "Group"), 60.0),
        (tr!("Acesso", "Permissions"), 80.0),
    ]
}

/// A file's date as the file browser shows it: DD/MM/YYYY in Portuguese, MM/DD/YYYY in English.
impl App {
    pub(crate) fn sidebar(&mut self, ui: &mut Ui) {
        let fill = ui.visuals().panel_fill;
        egui::Panel::left("side-tabs")
            .exact_size(28.0)
            .resizable(false)
            .frame(egui::Frame::new().fill(fill).inner_margin(2.0))
            .show(ui, |ui| {
                self.side_tab(ui, Side::Sessions, tr!("Sessões", "Sessions"), icon::BOOKMARKS);
                self.side_tab(ui, Side::Files, tr!("Arquivos", "Files"), icon::FOLDER_OPEN);
            });
        let Some(side) = self.side else { return };
        egui::Panel::left("side")
            .resizable(true)
            .default_size(292.0)
            .size_range(202.0..=700.0)
            .frame(egui::Frame::new().fill(fill).inner_margin(6.0))
            .show(ui, |ui| {
                // Keeps the width the person chose, whatever is inside.
                ui.set_min_width(ui.available_width());
                match side {
                    Side::Sessions => self.sessions(ui),
                    Side::Files => self.files(ui),
                }
            });
    }

    /// A tab with its label running upwards, like the original's.
    fn side_tab(&mut self, ui: &mut Ui, side: Side, label: &str, mark: &str) {
        let on = self.side == Some(side);
        let color = ui.visuals().text_color();
        let galley = ui.painter().layout_no_wrap(format!("{mark}  {label}"), FontId::proportional(13.0), color);
        let (rect, response) =
            ui.allocate_exact_size(Vec2::new(24.0, galley.size().x + 22.0), Sense::click());
        response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, label));
        let fill = if on {
            ACCENT.gamma_multiply(0.4)
        } else if response.hovered() {
            ui.visuals().widgets.hovered.weak_bg_fill
        } else {
            ui.visuals().faint_bg_color
        };
        ui.painter().rect_filled(rect, 4.0, fill);
        let at = egui::pos2(rect.center().x - galley.size().y / 2.0, rect.bottom() - 11.0);
        let text = egui::epaint::TextShape::new(at, galley, color).with_angle(-std::f32::consts::FRAC_PI_2);
        ui.painter().add(text);
        if response.clicked() {
            self.actions.push(Action::Side(side));
        }
    }

    // ---- saved connections ----

    fn sessions(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.filter)
                    .hint_text(trf!("{}  Filtrar", "{}  Filter", icon::MAGNIFYING_GLASS))
                    .desired_width(ui.available_width() - 38.0),
            );
            if icon_button(ui, icon::PLUS, Some(GREEN), tr!("Nova sessão", "New session")).clicked() {
                self.actions.push(Action::NewSession);
            }
        });
        let Some(vault) = &self.vault else { return };
        let wanted = self.filter.trim().to_lowercase();
        let matches = |b: &&Bookmark| {
            [&b.name, &b.distro, &b.host, &b.user, &b.folder, &b.notes].iter().any(|s| s.to_lowercase().contains(&wanted))
        };
        let mut shown: Vec<&Bookmark> = vault.data.bookmarks.iter().filter(matches).collect();
        shown.sort_by_key(|b| b.title().to_lowercase());
        let company = vault.data.company.ready().then(|| -> Vec<&Bookmark> {
            self.company.servers.iter().filter(matches).collect()
        });
        if vault.data.bookmarks.is_empty() && company.is_none() {
            ui.add_space(20.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new(icon::BOOKMARKS).size(34.0).color(weak(ui)));
                ui.label(RichText::new(tr!(
                    "Nenhuma conexão salva.\nCrie a primeira para guardá-la no cofre.",
                    "No saved connections.\nCreate the first one to keep it in the vault."
                )).color(weak(ui)));
                if theme::primary(ui, tr!("Nova sessão", "New session"), true).clicked() {
                    self.actions.push(Action::NewSession);
                }
            });
            return;
        }
        if shown.is_empty() && company.as_ref().is_none_or(Vec::is_empty) && !wanted.is_empty() {
            ui.label(RichText::new(tr!("Nada encontrado.", "Nothing found.")).color(weak(ui)));
        }
        let open: BTreeSet<u64> = self.tabs.iter().filter(|t| t.connected()).map(|t| t.bookmark.id).collect();
        let actions = &mut self.actions;
        let searching = !wanted.is_empty();
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            tree(ui, "", &shown, &open, searching, actions);
            if let Some(servers) = company {
                if !shown.is_empty() {
                    ui.add_space(6.0);
                    ui.separator();
                }
                company_part(ui, &self.company, &servers, &open, searching, actions);
            }
        });
    }

    /// What an empty pane shows: the saved connections, one click away.
    pub(crate) fn picker(&mut self, ui: &mut Ui, pane: usize, split: bool) {
        let Some(vault) = &self.vault else { return };
        let all = vault.data.bookmarks.iter().chain(&self.company.servers);
        let mut items: Vec<(u64, String, String, &str)> = all.map(|b| (b.id, b.title(), b.address(), mark(b))).collect();
        items.sort_by_key(|i| i.1.to_lowercase());
        let mut act = None;
        ui.vertical_centered(|ui| {
            ui.add_space(if split { 10.0 } else { (ui.available_height() * 0.16).min(110.0) });
            if !split {
                ui.label(RichText::new(icon::TERMINAL_WINDOW).size(58.0).color(ACCENT));
                ui.heading("MAO-SSHClient");
            }
            let text = if items.is_empty() {
                tr!(
                    "Crie uma sessão ou digite um endereço na caixa de conexão rápida.",
                    "Create a session or type an address in the quick connect box."
                )
            } else if split {
                tr!("Escolha a conexão deste quadro", "Choose the connection for this pane")
            } else {
                tr!("Escolha uma conexão para começar", "Choose a connection to start")
            };
            ui.label(RichText::new(text).color(weak(ui)));
            ui.add_space(8.0);
            if theme::primary(ui, tr!("Nova sessão", "New session"), true).clicked() {
                act = Some(Action::NewSession);
            }
            ui.add_space(8.0);
            egui::ScrollArea::vertical().show(ui, |ui| {
                for (id, title, address, mark) in &items {
                    let width = ui.available_width().min(420.0);
                    let (rect, r) = ui.allocate_exact_size(Vec2::new(width, 40.0), Sense::click());
                    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, title));
                    let v = ui.visuals();
                    let fill = if r.hovered() { v.widgets.hovered.weak_bg_fill } else { v.panel_fill };
                    let (color, dim) = (v.text_color(), weak(ui));
                    let p = ui.painter_at(rect);
                    p.rect_filled(rect, 6.0, fill);
                    let at = |x, y| rect.min + Vec2::new(x, y);
                    p.text(at(12.0, 20.0), Align2::LEFT_CENTER, *mark, FontId::proportional(20.0), BLUE);
                    p.text(at(42.0, 13.0), Align2::LEFT_CENTER, title, FontId::proportional(13.5), color);
                    p.text(at(42.0, 28.0), Align2::LEFT_CENTER, address, FontId::proportional(11.0), dim);
                    if r.clicked() {
                        act = Some(Action::Open(*id));
                    }
                }
            });
        });
        if let Some(a) = act {
            self.active = pane;
            self.actions.push(a);
        }
    }

    // ---- files ----

    fn files(&mut self, ui: &mut Ui) {
        let Some(id) = self.active_id().filter(|id| self.tab(*id).is_some()) else {
            ui.label(RichText::new(tr!("Abra uma conexão para ver os arquivos do servidor.", "Open a connection to see the server's files.")).color(weak(ui)));
            return;
        };
        let connected = self.tab(id).is_some_and(|t| t.connected());
        let tab = self.tabs.iter_mut().find(|t| t.id == id).expect("checked above");
        if let Some(why) = &tab.files.unavailable {
            ui.label(RichText::new(why).color(RED));
            return;
        }
        if tab.files.path.is_none() {
            let text = if connected { tr!("Abrindo a pasta…", "Opening the folder…") } else { tr!("Aguardando a conexão…", "Waiting for the connection…") };
            ui.label(RichText::new(text).color(weak(ui)));
            return;
        }
        if !connected {
            ui.disable();
        }

        let path = ui.add(egui::TextEdit::singleline(&mut tab.files.path_text).desired_width(f32::INFINITY));
        if path.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
            tab.sftp(SftpCommand::List(tab.files.path_text.trim().into()));
        }
        self.file_toolbar(ui, id);

        // Transfers and the follow box sit at the bottom; the list takes what's left.
        egui::Panel::bottom("files-bottom")
            .resizable(false)
            .frame(egui::Frame::new().inner_margin(egui::Margin { top: 4, ..Default::default() }))
            .show(ui, |ui| {
                let mut follow = self.settings.follow_folder;
                let r = ui.checkbox(&mut follow, tr!("Seguir a pasta do terminal", "Follow the terminal's folder"));
                if r.on_hover_text(tr!(
                    "Mostra aqui a pasta em que o terminal está (servidores Linux e terminais deste computador)",
                    "Shows here the folder the terminal is in (Linux servers and terminals on this computer)"
                )).changed() {
                    self.settings.follow_folder = follow;
                    self.save_soon();
                    self.tabs.iter().for_each(|t| t.send(Command::FollowFolder(follow)));
                }
                if let Some(tab) = self.tab_mut(id) {
                    transfers(ui, &mut tab.files);
                }
            });
        self.file_list(ui, id);
    }

    fn file_toolbar(&mut self, ui: &mut Ui, id: u64) {
        let hidden = self.settings.show_hidden;
        let Some(tab) = self.tabs.iter().find(|t| t.id == id) else { return };
        let Some(folder) = tab.files.path.clone() else { return };
        let selected = tab.files.selected_paths();
        let mut dialog = None;
        let mut hide = false;
        let mut pick = None;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(1.0, 1.0);
            if icon_button(ui, icon::ARROW_BEND_LEFT_UP, Some(GREEN), tr!("Pasta acima", "Parent folder")).clicked() {
                tab.sftp(SftpCommand::List(sftp::parent(&folder)));
            }
            if icon_button(ui, icon::ARROWS_CLOCKWISE, Some(GREEN), tr!("Atualizar", "Refresh")).clicked() {
                tab.refresh_files();
            }
            let some = !selected.is_empty();
            ui.add_enabled_ui(some, |ui| {
                if icon_button(ui, icon::DOWNLOAD_SIMPLE, Some(BLUE), tr!("Baixar o que está selecionado", "Download the selection")).clicked() {
                    pick = Some(Pick::Download);
                }
            });
            if icon_button(ui, icon::UPLOAD_SIMPLE, Some(BLUE), tr!("Enviar arquivos para esta pasta", "Upload files to this folder")).clicked() {
                pick = Some(Pick::Files);
            }
            if icon_button(ui, icon::FOLDER_SIMPLE_PLUS, Some(BLUE), tr!("Enviar uma pasta inteira", "Upload a whole folder")).clicked() {
                pick = Some(Pick::Folder);
            }
            if icon_button(ui, icon::FOLDER_PLUS, Some(YELLOW), tr!("Nova pasta", "New folder")).clicked() {
                dialog = Some(Dialog::Name(id, NameKind::Folder, String::new()));
            }
            if icon_button(ui, icon::FILE_PLUS, Some(YELLOW), tr!("Novo arquivo", "New file")).clicked() {
                dialog = Some(Dialog::Name(id, NameKind::File, String::new()));
            }
            ui.add_enabled_ui(some, |ui| {
                if icon_button(ui, icon::TRASH, Some(RED), tr!("Apagar o que está selecionado", "Delete the selection")).clicked() {
                    dialog = Some(Dialog::Delete(id, selected.clone()));
                }
            });
            let eye = if hidden { icon::EYE } else { icon::EYE_SLASH };
            hide = icon_button(ui, eye, None, tr!("Mostrar ou esconder arquivos ocultos", "Show or hide hidden files")).clicked();
        });
        if let Some(d) = dialog {
            self.ask(d);
        }
        if hide {
            self.settings.show_hidden = !hidden;
            self.save_soon();
        }
        if let Some(pick) = pick {
            self.pick_files(ui.ctx(), id, pick, selected);
        }
    }

    fn pick_files(&self, ctx: &egui::Context, id: u64, pick: Pick, selected: Vec<sftp::RemotePath>) {
        let dialog = rfd::AsyncFileDialog::new();
        match pick {
            Pick::Download => {
                let folder = dialog.set_title(tr!("Baixar para qual pasta?", "Download to which folder?")).pick_folder();
                self.pick(ctx, async move {
                    folder.await.map(|f| Message::DownloadPicked(id, selected, f.path().to_owned()))
                });
            }
            Pick::Files => {
                let files = dialog.set_title(tr!("Quais arquivos enviar?", "Which files to upload?")).pick_files();
                self.pick(ctx, async move {
                    let files = files.await?;
                    Some(Message::UploadPicked(id, files.iter().map(|f| f.path().to_owned()).collect()))
                });
            }
            Pick::Folder => {
                let folder = dialog.set_title(tr!("Qual pasta enviar?", "Which folder to upload?")).pick_folder();
                self.pick(ctx, async move {
                    folder.await.map(|f| Message::UploadPicked(id, vec![f.path().to_owned()]))
                });
            }
        }
    }

    fn file_list(&mut self, ui: &mut Ui, id: u64) {
        let hidden = self.settings.show_hidden;
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) else { return };
        let visible: Vec<usize> =
            (0..tab.files.entries.len()).filter(|i| hidden || !tab.files.entries[*i].name.starts_with('.')).collect();
        let columns = columns();
        let total: f32 = columns.iter().map(|c| c.1).sum();
        let mut dialog = None;
        let mut pick = None;
        let mut to_terminal = None;
        let back = ui.visuals().extreme_bg_color;
        egui::Frame::new().fill(back).show(ui, |ui| {
            egui::ScrollArea::both().auto_shrink([false, false]).id_salt(("files", id)).show_viewport(ui, |ui, view| {
                let width = total.max(view.width());
                let rows = visible.len() + 1; // the first row is ".."
                ui.set_width(width);
                ui.set_height(ROW * (rows + 1) as f32);
                let origin = ui.min_rect().min;
                let row_rect = |i: usize| {
                    Rect::from_min_size(origin + Vec2::new(0.0, ROW * (i + 1) as f32), Vec2::new(width, ROW))
                };
                let (text_color, dim) = (ui.visuals().text_color(), weak(ui));
                let first = (view.top() / ROW).floor().max(0.0) as usize;
                let last = ((view.bottom() / ROW).ceil() as usize).min(rows);
                for i in first..last {
                    let rect = row_rect(i);
                    let entry = i.checked_sub(1).map(|n| &tab.files.entries[visible[n]]);
                    let key = entry.map(|e| e.raw.as_bytes().to_vec());
                    let r = ui.interact(rect, Id::unique(("file", id, i)), Sense::click());
                    let name = entry.map_or("..", |e| e.name.as_str());
                    let picked = key.as_ref().is_some_and(|k| tab.files.selected.contains(k));
                    r.widget_info(|| egui::WidgetInfo::selected(egui::Role::ListBoxOption, true, picked, name));
                    if picked {
                        ui.painter().rect_filled(rect, 0.0, ACCENT.gamma_multiply(0.4));
                    } else if r.hovered() {
                        ui.painter().rect_filled(rect, 0.0, ui.visuals().widgets.hovered.weak_bg_fill);
                    }
                    let (mark, color) = match entry {
                        None => (icon::ARROW_BEND_LEFT_UP, GREEN),
                        Some(e) if e.is_dir => (icon::FOLDER, YELLOW),
                        Some(e) if e.is_link => (icon::LINK_SIMPLE, BLUE),
                        Some(_) => (icon::FILE, dim),
                    };
                    let left = rect.left_center() + Vec2::new(5.0, 0.0);
                    ui.painter().text(left, Align2::LEFT_CENTER, mark, FontId::proportional(15.0), color);
                    let cells = match entry {
                        None => [name.to_owned(), String::new(), String::new(), String::new(), String::new(), String::new()],
                        Some(e) => [
                            name.to_owned(),
                            if e.is_dir { String::new() } else { theme::bytes(e.size) },
                            e.modified.map(crate::theme::date).unwrap_or_default(),
                            e.owner.clone(),
                            e.group.clone(),
                            e.access.clone(),
                        ],
                    };
                    let mut x = rect.left();
                    for (n, (cell, (_, w))) in cells.iter().zip(columns).enumerate() {
                        let inset = if n == 0 { 25.0 } else { 5.0 };
                        let area = Rect::from_min_size(egui::pos2(x, rect.top()), Vec2::new(w - 4.0, ROW));
                        let at = area.left_center() + Vec2::new(inset, 0.0);
                        let color = if n == 0 { text_color } else { dim };
                        ui.painter_at(area.intersect(ui.clip_rect()))
                            .text(at, Align2::LEFT_CENTER, cell, FontId::proportional(12.5), color);
                        x += w;
                    }

                    let Some(key) = key else {
                        if r.double_clicked() {
                            let folder = tab.files.path.clone().expect("listed");
                            tab.sftp(SftpCommand::List(sftp::parent(&folder)));
                        }
                        continue;
                    };
                    let full = tab.files.full_path(&key).expect("listed");
                    if r.double_clicked() {
                        tab.sftp(SftpCommand::Enter(full));
                    } else if r.clicked() {
                        let m = ui.input(|i| i.modifiers);
                        click_row(&mut tab.files, &visible, i - 1, m.command, m.shift);
                    } else if r.secondary_clicked() && !picked {
                        click_row(&mut tab.files, &visible, i - 1, false, false);
                    }
                    let commands = &*tab;
                    r.context_menu(|ui| {
                        let selected = commands.files.selected_paths();
                        let one = selected.len() == 1;
                        if one && ui.button(trf!("{}  Abrir", "{}  Open", icon::ARROW_SQUARE_OUT)).clicked() {
                            commands.sftp(SftpCommand::Enter(selected[0].clone()));
                        }
                        if ui.button(trf!("{}  Baixar…", "{}  Download…", icon::DOWNLOAD_SIMPLE)).clicked() {
                            pick = Some(selected.clone());
                        }
                        if one && ui.button(trf!("{}  Renomear…", "{}  Rename…", icon::PENCIL_SIMPLE)).clicked() {
                            let name = sftp::file_name(&selected[0]);
                            dialog = Some(Dialog::Name(id, NameKind::Rename(selected[0].clone()), name.to_string()));
                        }
                        if ui.button(trf!("{}  Copiar o caminho", "{}  Copy the path", icon::COPY)).clicked() {
                            let paths: Vec<String> = selected.iter().map(|p| p.to_string()).collect();
                            ui.ctx().copy_text(paths.join("\n"));
                        }
                        if ui.button(trf!("{}  Escrever o caminho no terminal", "{}  Type the path in the terminal", icon::TERMINAL_WINDOW)).clicked() {
                            to_terminal = Some(selected.iter().map(|p| quote(&p.to_string())).collect::<Vec<_>>().join(" "));
                        }
                        ui.separator();
                        if ui.button(RichText::new(trf!("{}  Apagar…", "{}  Delete…", icon::TRASH)).color(RED)).clicked() {
                            dialog = Some(Dialog::Delete(id, selected.clone()));
                        }
                    });
                }

                // The heading stays put while the list scrolls under it.
                let top = Rect::from_min_size(egui::pos2(origin.x, origin.y + view.top()), Vec2::new(width, ROW));
                ui.painter().rect_filled(top, 0.0, ui.visuals().faint_bg_color);
                let mut x = top.left();
                for (n, (label, w)) in columns.iter().enumerate() {
                    let area = Rect::from_min_size(egui::pos2(x, top.top()), Vec2::new(*w, ROW));
                    let by = [SortBy::Name, SortBy::Size, SortBy::Modified].get(n).copied();
                    let mut text = label.to_string();
                    if let Some(by) = by {
                        let r = ui.interact(area, Id::unique(("sort", id, n)), Sense::click());
                        if r.clicked() {
                            let up = tab.files.sort.0 != by || !tab.files.sort.1;
                            tab.files.sort = (by, up);
                            tab.files.sort();
                        }
                        if tab.files.sort.0 == by {
                            text = format!("{text}  {}", if tab.files.sort.1 { icon::CARET_UP } else { icon::CARET_DOWN });
                        }
                    }
                    let at = area.left_center() + Vec2::new(5.0, 0.0);
                    ui.painter().text(at, Align2::LEFT_CENTER, text, FontId::proportional(12.0), text_color);
                    x += w;
                }
            });
        });
        if ui.input(|i| !i.raw.hovered_files.is_empty()) {
            let area = ui.min_rect();
            ui.painter().rect_filled(area, 4.0, Color32::from_black_alpha(170));
            ui.painter().text(area.center(), Align2::CENTER_CENTER, tr!("Solte para enviar", "Drop to upload"), FontId::proportional(16.0), Color32::WHITE);
        }
        if let Some(text) = to_terminal {
            tab.input(&crate::term::Input::Paste(text));
        }
        if let Some(d) = dialog {
            self.ask(d);
        }
        if let Some(selected) = pick {
            self.pick_files(ui.ctx(), id, Pick::Download, selected);
        }
    }
}

enum Pick {
    Download,
    Files,
    Folder,
}

fn click_row(files: &mut Files, visible: &[usize], row: usize, add: bool, range: bool) {
    let name = |files: &Files, row: usize| files.entries[visible[row]].raw.as_bytes().to_vec();
    if let (true, Some(from)) = (range, files.anchor.filter(|a| *a < visible.len())) {
        let names: Vec<_> = (from.min(row)..=from.max(row)).map(|r| name(files, r)).collect();
        files.selected = names.into_iter().collect();
        return;
    }
    let key = name(files, row);
    if !add {
        files.selected.clear();
        files.selected.insert(key);
    } else if !files.selected.remove(&key) {
        files.selected.insert(key);
    }
    files.anchor = Some(row);
}

/// Makes a path safe to put on a shell's command line.
pub(crate) fn quote(path: &str) -> String {
    if path.chars().all(|c| c.is_alphanumeric() || "/._-+,:@".contains(c)) {
        path.to_owned()
    } else {
        format!("'{}'", path.replace('\'', r"'\''"))
    }
}

fn transfers(ui: &mut Ui, files: &mut Files) {
    if files.transfers.is_empty() {
        return;
    }
    ui.separator();
    ui.horizontal(|ui| {
        ui.label(RichText::new(tr!("Transferências", "Transfers")).strong());
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.small_button(tr!("Limpar", "Clear")).clicked() {
                files.transfers.retain(|t| t.active());
            }
        });
    });
    egui::ScrollArea::vertical().max_height(150.0).id_salt("transfers").show(ui, |ui| {
        for t in files.transfers.iter().rev() {
            transfer(ui, t);
        }
    });
}

fn transfer(ui: &mut Ui, t: &Transfer) {
    let (done, total) = (t.done.load(Ordering::Relaxed), t.total.load(Ordering::Relaxed));
    let state = t.state();
    ui.horizontal(|ui| {
        let mark = if t.upload { icon::UPLOAD_SIMPLE } else { icon::DOWNLOAD_SIMPLE };
        ui.label(RichText::new(mark).color(BLUE));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if t.active() && icon_button(ui, icon::X, Some(RED), tr!("Cancelar a transferência", "Cancel the transfer")).clicked() {
                t.cancel.store(true, Ordering::Relaxed);
            }
            let (text, color) = match &state {
                TransferState::Waiting => (tr!("na fila", "queued").to_owned(), weak(ui)),
                TransferState::Running => (trf!("{} de {}", "{} of {}", theme::bytes(done), theme::bytes(total)), weak(ui)),
                TransferState::Done => (tr!("concluída", "done").into(), GREEN),
                TransferState::Cancelled => (tr!("cancelada", "canceled").into(), YELLOW),
                TransferState::Failed(_) => (tr!("falhou", "failed").into(), RED),
            };
            ui.label(RichText::new(text).size(11.5).color(color));
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.add(egui::Label::new(RichText::new(&t.label).size(12.0)).truncate());
            });
        });
    });
    match state {
        TransferState::Running => {
            let part = if total == 0 { 0.0 } else { done as f32 / total as f32 };
            ui.add(egui::ProgressBar::new(part).desired_height(5.0).fill(GREEN));
        }
        TransferState::Failed(why) => {
            ui.label(RichText::new(why).size(11.5).color(RED));
        }
        _ => {}
    }
}

/// The company's servers, under the saved sessions.
fn company_part(
    ui: &mut Ui,
    company: &Company,
    servers: &[&Bookmark],
    open: &BTreeSet<u64>,
    searching: bool,
    actions: &mut Vec<Action>,
) {
    let inside = company.session.is_some();
    ui.horizontal(|ui| {
        ui.label(RichText::new(icon::VAULT).size(15.0).color(if inside { GREEN } else { weak(ui) }));
        let name = ui.label(RichText::new(tr!("Vault da empresa", "Company Vault")).strong());
        if let Some(session) = &company.session {
            name.on_hover_text(trf!("Você entrou como {}", "Signed in as {}", session.who()));
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if inside {
                if icon_button(ui, icon::SIGN_OUT, None, tr!("Sair do Vault (os terminais abertos continuam)", "Sign out of Vault (open terminals stay)")).clicked() {
                    actions.push(Action::CompanyLeave);
                }
                if company.busy {
                    ui.spinner();
                } else if icon_button(ui, icon::ARROWS_CLOCKWISE, Some(GREEN), tr!("Atualizar a lista", "Refresh the list")).clicked() {
                    actions.push(Action::CompanyRefresh);
                }
            } else if ui.button(tr!("Entrar", "Sign in")).clicked() {
                actions.push(Action::Company);
            }
        });
    });
    let mut note = |text: String, color| drop(ui.label(RichText::new(text).size(12.0).color(color)));
    let dim = Color32::GRAY;
    if !company.error.is_empty() {
        note(sentence(&company.error), RED);
    } else if inside && !company.busy && company.servers.is_empty() {
        note(tr!("Nenhum servidor liberado para a sua conta.", "No servers are allowed for your account.").into(), dim);
    }
    match company.broken {
        0 => {}
        1 => note(tr!("1 servidor está sem endereço válido no Vault.", "1 server has no valid address in Vault.").into(), YELLOW),
        n => note(trf!("{n} servidores estão sem endereço válido no Vault.", "{n} servers have no valid address in Vault."), YELLOW),
    }
    ui.push_id("company", |ui| tree(ui, "", servers, open, searching, actions));
}

/// A server, or a terminal of this computer.
fn mark(b: &Bookmark) -> &'static str {
    if b.kind == Kind::Ssh { icon::DESKTOP_TOWER } else { icon::TERMINAL_WINDOW }
}

/// Folders first, then the connections directly in `at`. Folder names may nest with "/".
fn tree(ui: &mut Ui, at: &str, items: &[&Bookmark], open: &BTreeSet<u64>, searching: bool, actions: &mut Vec<Action>) {
    let inside = |folder: &str| -> Option<String> {
        let rest = if at.is_empty() { folder } else { folder.strip_prefix(at)?.strip_prefix('/')? };
        let next = rest.split('/').next().unwrap_or("");
        (!next.is_empty()).then(|| if at.is_empty() { next.to_owned() } else { format!("{at}/{next}") })
    };
    let folders: BTreeSet<String> = items.iter().filter_map(|b| inside(&b.folder)).collect();
    for folder in folders {
        let name = folder.rsplit('/').next().unwrap_or(&folder);
        let title = RichText::new(format!("{}  {name}", icon::FOLDER)).size(13.0);
        let header = egui::CollapsingHeader::new(title)
            .id_salt(("folder", &folder))
            .default_open(true)
            .open(searching.then_some(true))
            .show(ui, |ui| tree(ui, &folder, items, open, searching, actions));
        header.header_response.context_menu(|ui| {
            if ui.button(trf!("{}  Conectar todas desta pasta", "{}  Connect all in this folder", icon::PLUGS_CONNECTED)).clicked() {
                let company = items.iter().any(|b| b.company.is_some());
                actions.push(Action::OpenFolder(folder.clone(), company));
            }
        });
    }
    for b in items.iter().filter(|b| b.folder == at) {
        let (rect, r) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 24.0), Sense::click());
        r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, b.title()));
        if r.hovered() || r.context_menu_opened() {
            ui.painter().rect_filled(rect, 4.0, ui.visuals().widgets.hovered.weak_bg_fill);
        }
        let p = ui.painter_at(rect);
        let color = if open.contains(&b.id) { GREEN } else { BLUE };
        let left = rect.left_center() + Vec2::new(6.0, 0.0);
        p.text(left, Align2::LEFT_CENTER, mark(b), FontId::proportional(16.0), color);
        let left = rect.left_center() + Vec2::new(29.0, 0.0);
        p.text(left, Align2::LEFT_CENTER, b.title(), FontId::proportional(13.0), ui.visuals().text_color());
        if r.double_clicked() {
            actions.push(Action::Open(b.id));
        }
        r.context_menu(|ui| {
            // The company's list is kept in its Vault: here it's only for connecting.
            let last = if b.company.is_some() { 1 } else { 5 };
            for (mark, label, action) in [
                (icon::PLUGS_CONNECTED, tr!("Conectar", "Connect"), Action::Open(b.id)),
                (icon::TEXTBOX, tr!("Dar um nome…", "Name it…"), Action::RenameSaved(b.id)),
                (icon::PENCIL_SIMPLE, tr!("Editar…", "Edit…"), Action::Edit(b.id)),
                (icon::COPY, tr!("Duplicar…", "Duplicate…"), Action::Copy(b.id)),
                (icon::TRASH, tr!("Apagar…", "Delete…"), Action::Remove(b.id)),
            ]
            .into_iter()
            .take(last)
            {
                if ui.button(format!("{mark}  {label}")).clicked() {
                    actions.push(action);
                }
            }
        });
        let notes = if b.notes.is_empty() { String::new() } else { format!("\n{}", b.notes) };
        r.on_hover_text(trf!("{}{notes}\nDois cliques para conectar", "{}{notes}\nDouble-click to connect", b.address()));
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn paths_are_quoted_for_the_shell() {
        assert_eq!(super::quote("/home/ana/a-b.txt"), "/home/ana/a-b.txt");
        assert_eq!(super::quote("/x/dois nomes"), "'/x/dois nomes'");
        assert_eq!(super::quote("/x/a'; reboot"), r"'/x/a'\''; reboot'");
    }
}
