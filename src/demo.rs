//! Development only (`--features devtools`): opens the program with practice servers that run
//! inside it, and drives it with real key presses, to look at every screen without any real host.

#[allow(dead_code)]
#[path = "../tests/support/server.rs"]
pub(crate) mod server;
#[allow(dead_code)]
#[path = "../tests/support/hashi.rs"]
pub(crate) mod hashi;

use std::path::PathBuf;

use eframe::egui::{self, Event, Key, Modifiers};
use mao_sshclient::app::{Action, App, Layout, Side};
use mao_sshclient::sftp::SftpCommand;
use mao_sshclient::update::State;
use mao_sshclient::vault::{AuthKind, Bookmark, Kind, KnownHost, Vault};
use server::{start, Login, TestServer};

pub(crate) fn press(raw: &mut egui::RawInput, key: Key, modifiers: Modifiers) {
    for pressed in [true, false] {
        raw.events.push(Event::Key { key, physical_key: None, pressed, repeat: false, modifiers });
    }
}

fn type_line(raw: &mut egui::RawInput, text: &str) {
    raw.events.extend(text.chars().map(|c| Event::Text(c.to_string())));
    press(raw, Key::Enter, Modifiers::NONE);
}

/// One half of a click: real ones never go down and up in the same frame.
fn mouse(raw: &mut egui::RawInput, x: f32, y: f32, pressed: bool) {
    let pos = egui::pos2(x, y);
    raw.events.push(Event::PointerMoved(pos));
    raw.events.push(Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE });
}

pub fn prepare(app: &mut App, ctx: &egui::Context, scene: &str) {
    let base = PathBuf::from(format!("target/demo-{:x}", rand::random::<u32>()));
    let home = base.join("home/ana");
    for dir in ["projetos", "site", "fotos", ".config"] {
        std::fs::create_dir_all(home.join(dir)).unwrap();
    }
    for (name, size) in [("backup.sh", 1_840), ("leia-me.txt", 612), ("banco.sql.gz", 48_300_112), ("relatório.pdf", 903_400), (".bashrc", 3_771)] {
        std::fs::File::create(home.join(name)).unwrap().set_len(size).unwrap();
    }
    let key = server::new_key();
    let company = app.runtime.block_on(hashi::start());
    let authority = Some(company.ca.clone());
    let login = Login { authority, password: Some("certa".into()), public_key: Some(key.public_key().clone()), ..Default::default() };
    let servers: Vec<TestServer> = app.runtime.block_on(async {
        let mut all = Vec::new();
        for name in ["web-1", "web-2", "banco", "backup"] {
            all.push(start(base.clone(), login.clone(), name).await);
        }
        all
    });
    let mut vault = Vault::create(&base.join("vault.json"), "Pratica-123").unwrap();
    for (server, (name, folder)) in servers.iter().zip([
        ("Site principal", "Produção"),
        ("Site reserva", "Produção"),
        ("Banco de dados", "Produção/Dados"),
        ("Cópias", ""),
    ]) {
        vault.put(Bookmark {
            name: name.into(),
            folder: folder.into(),
            host: "127.0.0.1".into(),
            port: server.port,
            user: "ana".into(),
            password: "certa".into(),
            key_text: match name {
                "Site principal" | "Site reserva" => key.to_openssh(Default::default()).unwrap().to_string(),
                "Banco de dados" => server::new_key().to_openssh(Default::default()).unwrap().to_string(),
                _ => String::new(),
            },
            ..Default::default()
        });
        if scene != "host" {
            vault.data.known_hosts.push(KnownHost { host: "127.0.0.1".into(), port: server.port, key: server.key.clone() });
        }
    }
    company.state.lock().unwrap().servers = [
        ("Portal", "", 0),
        ("Fila de pedidos", "Loja/", 1),
        ("Estoque", "Loja/", 2),
        ("Relatórios", "", 3),
    ]
    .map(|(name, folder, n)| {
        let data = serde_json::json!({ "host": "127.0.0.1", "port": servers[n].port, "user": "ana" });
        (format!("mao-sshclient/{folder}{name}"), Some(data))
    })
    .to_vec();
    if ["company-in", "company-wrong", "company-out", "company-lock"].iter().any(|s| scene.starts_with(s)) {
        vault.data.company =
            mao_sshclient::company::Config { address: company.address.clone(), user: "ana".into(), ..Default::default() };
    }
    let logs = std::path::absolute(base.join("logs")).unwrap();
    if scene.starts_with("record") {
        vault.data.settings.record = true;
        vault.data.settings.record_folder = logs.display().to_string();
    }
    let mut other = Vault::create(&base.join("outro.json"), "Outra-1234").unwrap();
    other.put(Bookmark { name: "Vindo do outro".into(), host: "127.0.0.1".into(), port: 22, ..Default::default() });
    other.save().unwrap();
    let other = other.path().to_owned();
    vault.data.settings.dark = !scene.ends_with("-light");
    // Never the real page of releases: one that announces a version far ahead, or nobody at all.
    app.releases = "http://127.0.0.1:9/releases".into();
    vault.data.settings.check_updates = scene.starts_with("update");
    if scene.starts_with("update") && !scene.starts_with("update-failed") {
        let github = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        app.releases = format!("http://{}/releases", github.local_addr().unwrap());
        let latest = if scene.starts_with("update-none") { env!("CARGO_PKG_VERSION") } else { "99.0.0" };
        std::thread::spawn(move || {
            use std::io::{Read, Write};
            for mut c in github.incoming().flatten() {
                c.read(&mut [0; 4096]).ok();
                write!(c, "HTTP/1.1 302 Found\r\nLocation: /releases/tag/v{latest}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").ok();
            }
        });
    }
    if !scene.starts_with("gate") {
        app.unlock(ctx, vault);
    }

    let scene = scene.trim_end_matches("-light").to_owned();
    app.script = Some(Box::new(move |app, ctx, raw, frame| {
        let open = |app: &mut App, n: u64| (1..=n).for_each(|id| app.act(ctx, Action::Open(id)));
        let ctrl_alt = Modifiers::CTRL | Modifiers::ALT;
        match (scene.as_str(), frame) {
            ("host", 5) => open(app, 1),
            ("editor", 5) => press(raw, Key::N, Modifiers::CTRL | Modifiers::SHIFT),
            ("settings", 5) => app.act(ctx, Action::Settings),
            // Found on opening; then the button in Settings.
            ("update", 5) => open(app, 1),
            ("update-settings" | "update-none" | "update-failed", 5) => app.act(ctx, Action::Settings),
            ("update-settings" | "update-none" | "update-failed", 60) => app.act(ctx, Action::CheckUpdate),
            ("help", 5) => press(raw, Key::H, Modifiers::CTRL | Modifiers::SHIFT),
            ("licenses", 5) => app.ask(mao_sshclient::dialogs::Dialog::Licenses),
            ("files", 5) => {
                open(app, 1);
                app.side = Some(Side::Files);
            }
            ("files", 60) => type_line(raw, "ls"),
            ("files", 70) => type_line(raw, "df -h"),
            ("files", 80) => raw.events.extend("coração ~ç".chars().map(|c| Event::Text(c.to_string()))),
            ("paste", 5) => open(app, 1),
            ("columns" | "rows" | "four" | "multi" | "multi-remove" | "multi-add" | "multi-out" | "multi-back" | "multi-out-close" | "empty", 5) => open(app, if scene == "empty" { 1 } else { 4 }),
            ("columns", 50) => press(raw, Key::Num2, ctrl_alt),
            ("rows", 50) => press(raw, Key::Num3, ctrl_alt),
            ("four" | "empty", 50) => press(raw, Key::Num4, ctrl_alt),
            ("multi", 50) => app.act(ctx, Action::Multi),
            ("multi", 55) => app.tabs[3].multi = false,
            ("multi", 60) => type_line(raw, "uptime"),
            // The fourth, which has the keyboard, leaves the MultiCast screen by its button.
            ("multi-remove" | "multi-add" | "multi-out" | "multi-back" | "multi-out-close", 48) => {
                app.tabs[0].name = Some("Um nome de sessão comprido demais para caber inteiro no alto do seu terminal, mesmo largo".into());
            }
            ("multi-remove" | "multi-add" | "multi-out" | "multi-back" | "multi-out-close", 50) => app.act(ctx, Action::Multi),
            ("multi-remove" | "multi-add" | "multi-out" | "multi-back" | "multi-out-close", 56 | 57) => mouse(raw, 1104.0, 450.0, frame == 56),
            ("multi-remove" | "multi-add" | "multi-out" | "multi-back" | "multi-out-close", 64) => type_line(raw, "uptime"),
            // It comes back unticked before, and gets what is typed again.
            ("multi-add", 72) => {
                assert!(app.multi && !app.tabs[3].in_multi, "the button took it off");
                app.tabs[3].multi = false;
                app.act(ctx, Action::MultiMember(4, true));
            }
            ("multi-add", 80) => type_line(raw, "ls"),
            // Its tab shows it alone; MultiCast then returns with the same three.
            ("multi-out", 72) => app.act(ctx, Action::Select(4)),
            ("multi-out", 78) => {
                assert!(!app.multi && app.active_id() == Some(4));
                type_line(raw, "whoami");
            }
            ("multi-out", 86) => app.act(ctx, Action::Multi),
            ("multi-out", 94) => type_line(raw, "ls"),
            // With the mouse: the tab of the removed one, then the tab of one that stayed.
            ("multi-back", 70 | 71) => mouse(raw, 820.0, 71.0, frame == 70),
            ("multi-back", 76) => {
                assert!(!app.multi && app.active_id() == Some(4), "it shows alone");
                type_line(raw, "whoami");
            }
            ("multi-back", 82 | 83) => mouse(raw, 480.0, 71.0, frame == 82),
            ("multi-back", 88) => {
                assert!(app.multi && app.active_id() == Some(2), "MultiCast came back by the tab");
                type_line(raw, "ls");
            }
            // Left by its button, it's over: the tabs don't bring it back.
            ("multi-back", 98) => app.act(ctx, Action::Multi),
            ("multi-back", 102) => app.act(ctx, Action::Select(3)),
            // A session opened meanwhile stays out; closing those in front brings MultiCast back.
            ("multi-out-close", 70) => app.act(ctx, Action::Select(4)),
            ("multi-out-close", 74) => app.act(ctx, Action::Open(1)),
            ("multi-out-close", 90) => {
                assert!(!app.multi && app.active_id() == Some(5) && !app.tabs[4].in_multi);
                app.act(ctx, Action::Close(4));
                app.act(ctx, Action::Close(5));
            }
            ("multi-out-close", 96) => type_line(raw, "ls"),
            ("four", 60) => type_line(raw, "uptime"),
            // MultiCast after the end: the fourth is unticked and goes on. In "-mixed" only one ended.
            ("multi-ended" | "multi-close" | "multi-again" | "multi-mixed", 5) => open(app, 4),
            ("multi-ended" | "multi-close" | "multi-again" | "multi-mixed", 50) => {
                app.act(ctx, Action::Multi);
                app.tabs[3].multi = false;
                if scene == "multi-mixed" {
                    app.tabs[1].multi = false;
                    app.tabs[2].multi = false;
                }
            }
            ("multi-ended" | "multi-close" | "multi-again" | "multi-mixed", 55) => type_line(raw, "exit"),
            ("multi-mixed", 75) => {
                app.tabs[1].multi = true;
                app.tabs[2].multi = true;
            }
            ("multi-close", 80) => press(raw, Key::Enter, Modifiers::NONE),
            ("multi-again", 80) => press(raw, Key::R, Modifiers::NONE),
            ("multi-mixed", 80) => {
                // As a keyboard does it: a key and its text, S, R and the space bar among them.
                for (key, text) in [(Key::L, "l"), (Key::S, "s"), (Key::Space, " "), (Key::R, "r")] {
                    press(raw, key, Modifiers::NONE);
                    raw.events.push(Event::Text(text.into()));
                }
                press(raw, Key::Enter, Modifiers::NONE);
            }
            ("ended", 5) => open(app, 1),
            ("ended", 60) => type_line(raw, "exit"),
            // Reconnects with R, then closes again.
            ("again", 5) => open(app, 1),
            ("again", 50) => type_line(raw, "exit"),
            ("again", 70) => press(raw, Key::R, Modifiers::NONE),
            // The space bar closes the tab of an ended session, and only then.
            ("space", 5) => open(app, 2),
            ("space", 50) => press(raw, Key::Space, Modifiers::NONE),
            ("space", 55) => type_line(raw, "exit"),
            ("space", 75) => press(raw, Key::Space, Modifiers::NONE),
            // Only the mouse: files tab, a folder with two clicks, a tab, then the divider.
            ("mouse", 5) => open(app, 3),
            ("mouse", 50 | 52) => mouse(raw, 157.0, 28.0, frame == 50),
            ("mouse", 74..=77) => mouse(raw, 90.0, 208.0, frame % 2 == 0),
            ("mouse", 100 | 101) => mouse(raw, 310.0, 72.0, frame == 100),
            ("mouse", 104) => type_line(raw, "uptime"),
            ("transfer", 5) => {
                open(app, 1);
                app.side = Some(Side::Files);
                std::fs::write(home.join("../video.mp4"), vec![1u8; 260_000_000]).unwrap();
            }
            ("transfer", 60) => {
                let near = |name: &str| std::path::absolute(home.join(name)).unwrap();
                app.upload(1, vec![near("leia-me.txt")]);
                app.upload(1, vec![near("../video.mp4")]);
            }
            // A quick connection, saved with a name typed in the question.
            ("name" | "name-ask", 5) => {
                let (host, port) = ("127.0.0.1".into(), servers[1].port);
                app.connect(ctx, Bookmark { host, port, user: "ana".into(), ..Default::default() });
            }
            ("name" | "name-ask", 40) => type_line(raw, "certa"),
            ("name", 75 | 76) => mouse(raw, 560.0, 414.0, frame == 75),
            ("name", 80) => type_line(raw, "Loja virtual"),
            // The tab of a saved session gets a name of its own; the vault keeps the other.
            ("rename", 5) => open(app, 1),
            ("rename", 50) => press(raw, Key::F2, Modifiers::CTRL),
            ("rename", 60) => type_line(raw, " novo"),
            // Named in the vault meanwhile: only the tab without a name of its own follows.
            ("rename-saved", 5) => (0..2).for_each(|_| app.act(ctx, Action::Open(1))),
            ("rename-saved", 50) => app.tabs[0].name = Some("Só aqui".into()),
            ("rename-saved", 55) => app.act(ctx, Action::RenameSaved(1)),
            ("rename-saved", 65) => type_line(raw, " novo"),
            // Colors, and the first tab dragged to the third place, a little at a time.
            ("tabs" | "tabs-split" | "tabs-multi", 5) => open(app, 4),
            ("tabs" | "tabs-split" | "tabs-multi", 50) => {
                for (id, n) in [(1, 0), (2, 3), (4, 5)] {
                    app.act(ctx, Action::ColorTab(id, Some(mao_sshclient::theme::tab_colors()[n].0)));
                }
                match scene.as_str() {
                    "tabs-split" => app.act(ctx, Action::Layout(Layout::Four)),
                    "tabs-multi" => app.act(ctx, Action::Multi),
                    _ => {}
                }
            }
            ("tabs" | "tabs-split" | "tabs-multi", 60) => mouse(raw, 300.0, 71.0, true),
            ("tabs" | "tabs-split" | "tabs-multi", 61..=76) => {
                raw.events.push(Event::PointerMoved(egui::pos2(300.0 + 22.0 * (frame - 60) as f32, 73.0)));
            }
            ("tabs" | "tabs-split" | "tabs-multi", 78) => mouse(raw, 652.0, 73.0, false),
            ("tabs" | "tabs-split" | "tabs-multi", 84) => type_line(raw, "uptime"),
            // Its menu, by the right button, and a color with a click.
            ("tab-menu" | "tab-color", 5) => open(app, 2),
            ("tab-menu" | "tab-color", 50 | 51) => {
                let pos = egui::pos2(300.0, 71.0);
                let (button, pressed) = (egui::PointerButton::Secondary, frame == 50);
                raw.events.push(Event::PointerMoved(pos));
                raw.events.push(Event::PointerButton { pos, button, pressed, modifiers: Modifiers::NONE });
            }
            ("tab-menu" | "tab-color", 60 | 61) => mouse(raw, 340.0, 275.0, frame == 60),
            ("tab-color", 70..=74) => raw.events.push(Event::PointerMoved(egui::pos2(340.0 + 45.0 * (frame - 70) as f32, 275.0))),
            ("tab-color", 80 | 81) => mouse(raw, 520.0, 310.0, frame == 80),
            // A new session that signs in with a key picked from the vault.
            ("key" | "key-list", 5) => app.act(ctx, Action::NewSession),
            ("key" | "key-list", 20) => raw.events.push(Event::Text("Loja".into())),
            ("key" | "key-list", 24 | 25) => mouse(raw, 520.0, 333.0, frame == 24),
            ("key" | "key-list", 28) => raw.events.push(Event::Text("127.0.0.1".into())),
            ("key" | "key-list", 32 | 33) => mouse(raw, 540.0, 398.0, frame == 32),
            ("key" | "key-list", 40 | 41) => mouse(raw, 714.0, 316.0, frame == 40),
            ("key" | "key-list", 44) => press(raw, Key::A, Modifiers::COMMAND),
            ("key" | "key-list", 46) => raw.events.push(Event::Text(servers[0].port.to_string())),
            ("key" | "key-list", 50 | 51) => mouse(raw, 520.0, 349.0, frame == 50),
            ("key" | "key-list", 54) => raw.events.push(Event::Text("ana".into())),
            ("key" | "key-list", 60 | 61) => mouse(raw, 500.0, 414.0, frame == 60),
            ("key", 70 | 71) => mouse(raw, 500.0, 476.0, frame == 70),
            ("key", 80 | 81) => mouse(raw, 744.0, 555.0, frame == 80),
            // A terminal of this computer, chosen in the form; its shell knows nothing of the person's.
            ("local" | "local-form", 5) => {
                let home = std::path::absolute(&home).unwrap();
                for (name, value) in [("SHELL", "/bin/sh"), ("PS1", "ana@notebook:~$ "), ("HOME", home.to_str().unwrap())] {
                    std::env::set_var(name, value);
                }
                app.act(ctx, Action::NewSession);
            }
            ("local" | "local-form", 20) => raw.events.push(Event::Text("Meu computador".into())),
            ("local" | "local-form", 24 | 25) => mouse(raw, 481.0, 301.0, frame == 24),
            ("local", 40 | 41) => mouse(raw, 735.0, 470.0, frame == 40),
            ("local", 60) => type_line(raw, "ls"),
            // The files beside it, following the terminal and then through a link. On Windows it's a real WSL.
            ("local-files", 5) => {
                if !cfg!(windows) {
                    std::env::set_var("SHELL", "/bin/sh");
                    std::env::set_var("PS1", "ana@notebook:~$ ");
                }
                app.settings.follow_folder = true;
                app.side = Some(Side::Files);
                app.connect(ctx, Bookmark { kind: Kind::local(), remote_dir: "/usr".into(), ..Default::default() });
            }
            ("local-files", 50) => type_line(raw, "clear; cd /"),
            // Prompts with icons: with and without a space after them, and bands with round ends.
            ("icons", 5) => app.connect(ctx, Bookmark { kind: Kind::local(), ..Default::default() }),
            ("icons", 60) => {
                let band = "\x1b[34m\u{e0b6}\x1b[44;97m \u{f015} ~ \x1b[34;42m\u{e0b0}\x1b[30m \u{e0a0} main \u{f044} 2 \u{eb4b} 1 \x1b[0;32m\u{e0b4}\x1b[0m";
                let text = format!(
                    "\r\n\r\n{band}\r\n\r\n\x1b[30;47m ana@notebook \x1b[37;46m\u{e0b0}\x1b[30m \u{f015} \x1b[0;36m\u{e0b0}\x1b[0m\r\n\r\n\
                     \u{f015} \u{f115} \u{f044} \u{e235} \u{f09b} \u{f17c} \u{f00c} \u{f023} \u{f0001} |\r\n\
                     \u{f015}\u{f115}\u{f044}\u{e235}\u{f09b}\u{f17c}\u{f00c}\u{f023}\u{f0001}|\r\n\u{f015}casa \u{f115}pasta|\r\n"
                );
                app.tabs[0].terminal.lock().unwrap().feed(text.as_bytes());
            }
            // Starts at a link to a folder: the browser shows the real one.
            ("local-link", 5) => {
                app.side = Some(Side::Files);
                app.connect(ctx, Bookmark { kind: Kind::local(), remote_dir: "/bin".into(), ..Default::default() });
            }
            // Changes made through the browser, in a folder of its own inside /tmp.
            ("local-change", 5) => {
                app.side = Some(Side::Files);
                let command = "d=/tmp/mao-sshclient-cena; mkdir -p $d/pasta; cd $d; ln -sfn $d/pasta atalho; echo oi > a:b.txt".into();
                app.connect(ctx, Bookmark { kind: Kind::local(), command, ..Default::default() });
            }
            ("local-change", 70) => {
                let at = |name: &str| format!("/tmp/mao-sshclient-cena/{name}").as_str().into();
                let tab = &app.tabs[0];
                tab.sftp(SftpCommand::Rename(at("a:b.txt"), at("c?d ação.txt")));
                tab.sftp(SftpCommand::NewFolder(at("nova")));
                tab.sftp(SftpCommand::Delete(vec![at("atalho")]));
                let files = vec![std::path::absolute(home.join("leia-me.txt")).unwrap()];
                tab.sftp(SftpCommand::Upload { files, to: at("pasta"), keep_dates: true });
            }
            ("local-change", 105) => app.tabs[0].sftp(SftpCommand::List("/tmp/mao-sshclient-cena".into())),
            // How the form looks on Windows, for a session of the WSL.
            ("local-wsl", 5) => {
                let b = &mut app.vault.as_mut().unwrap().data.bookmarks[1];
                (b.kind, b.name, b.distro) = (Kind::Wsl, "Meu Linux".into(), "Ubuntu".into());
                app.act(ctx, Action::Edit(2));
            }
            // Opened on another system, it says why it can't.
            ("local-other", 5) => {
                app.vault.as_mut().unwrap().data.bookmarks[1].kind = Kind::Wsl;
                open(app, 2);
            }
            // A saved session changes to another key of the vault.
            ("key-edit", 5) => {
                app.vault.as_mut().unwrap().data.bookmarks[1].auth = AuthKind::Key;
                app.act(ctx, Action::Edit(2));
            }
            ("key-edit", 40 | 41) => mouse(raw, 500.0, 414.0, frame == 40),
            ("key-edit", 60 | 61) => mouse(raw, 500.0, 446.0, frame == 60),
            ("key-edit", 80 | 81) => mouse(raw, 640.0, 555.0, frame == 80),
            // The company's Vault: the form, a wrong password, and all the way to a terminal.
            ("company", 5) => mouse(raw, 210.0, 28.0, true),
            ("company", 6) => mouse(raw, 210.0, 28.0, false),
            ("company", 20) => raw.events.push(Event::Text("vault.exemplo:8200".into())),
            // The picture in docs/howto-vault-hashicorp.md, with that guide's values. Nobody is called.
            ("howto-vault", 5) => app.ask(mao_sshclient::dialogs::Dialog::Company(Box::new(
                mao_sshclient::dialogs::CompanyForm::new(mao_sshclient::company::Config {
                    user: "SEU_USUARIO".into(),
                    servers: "servidores".into(),
                    ssh_role: "cloud".into(),
                    ..Default::default()
                }),
            ))),
            ("howto-vault", 20) => raw.events.push(Event::Text("https://seu.vault.com.br:8200".into())),
            ("howto-vault", 30 | 33 | 36) => press(raw, Key::Tab, Modifiers::NONE),
            ("howto-vault", 40) => raw.events.push(Event::Text("************".into())),
            ("company-wrong" | "company-in" | "company-lock", 5) => app.act(ctx, Action::Company),
            ("company-wrong", 20) => type_line(raw, "errada"),
            ("company-in" | "company-lock", 20) => type_line(raw, hashi::PASSWORD),
            ("company-in" | "company-lock", 70) => {
                let id = app.company.servers.iter().find(|b| b.name == "Estoque").expect("the list came").id;
                app.act(ctx, Action::Open(id));
            }
            ("company-lock", 100) => app.act(ctx, Action::Lock),
            // The output of a session kept in a file, and turned off in the settings meanwhile.
            ("record", 5) => open(app, 2),
            ("record", 50) => type_line(raw, "uptime"),
            ("record", 70) => app.settings.record = false,
            ("record", 80) => type_line(raw, "ls"),
            ("record-settings", 5) => app.act(ctx, Action::Settings),
            ("gate-import", 5) => app.offer_import(other.clone()),
            ("import", 5) => app.offer_import(other.clone()),
            ("import-done", 5) => app.offer_import(other.clone()),
            ("import-done", 20) => type_line(raw, "Outra-1234"),
            ("lock", 5) => open(app, 2),
            ("lock", 60) => app.act(ctx, Action::Lock),
            (_, 116) => {
                let lines: Vec<_> = servers.iter().map(|s| s.seen.lock().unwrap().lines.clone()).collect();
                println!("{scene}: panes {:?} multi {} typed {lines:?}", app.panes, app.multi);
                match scene.as_str() {
                    "multi" => {
                        assert!(lines[..3].iter().all(|l| l == &["uptime"]), "every included terminal got it");
                        assert!(lines[3].is_empty(), "the unticked one did not");
                    }
                    "multi-remove" => {
                        assert!(app.multi && app.tabs[3].connected() && !app.tabs[3].in_multi);
                        assert!(lines[..3].iter().all(|l| l == &["uptime"]), "typing goes on in the others");
                        assert!(lines[3].is_empty(), "the removed one gets nothing");
                    }
                    "multi-add" => {
                        assert!(lines[..3].iter().all(|l| l == &["uptime", "ls"]));
                        assert_eq!(lines[3], ["ls"], "back, and only with what came after");
                    }
                    "multi-out" => {
                        assert!(app.multi && !app.tabs[3].in_multi, "the same group returned");
                        assert!(lines[..3].iter().all(|l| l == &["uptime", "ls"]));
                        assert_eq!(lines[3], ["whoami"]);
                    }
                    "multi-back" => {
                        assert!(!app.multi && app.active_id() == Some(3), "left for good");
                        assert!(lines[..3].iter().all(|l| l == &["uptime", "ls"]));
                        assert_eq!(lines[3], ["whoami"]);
                    }
                    "multi-out-close" => {
                        assert!(app.multi && app.tabs.len() == 3);
                        assert!(lines[..3].iter().all(|l| l == &["uptime", "ls"]));
                    }
                    "update" | "update-settings" => assert_eq!(app.update, State::Newer("99.0.0".into())),
                    "update-none" => assert_eq!(app.update, State::Current),
                    "update-failed" => assert!(matches!(app.update, State::Failed(_))),
                    "settings" => assert_eq!(app.update, State::Unknown, "unticked, nobody is asked"),
                    "multi-close" => {
                        let left: Vec<_> = app.tabs.iter().map(|t| t.id).collect();
                        assert_eq!(left, [4], "Enter closed every ended one and only them");
                        assert!(app.tabs[0].connected() && !app.multi && app.active_id() == Some(4));
                    }
                    "multi-again" => {
                        assert!(app.tabs.iter().all(|t| t.connected()));
                        let attempts: Vec<_> = app.tabs.iter().map(|t| t.attempt).collect();
                        assert_eq!(attempts, [2, 2, 2, 1], "R reconnected every ended one and only them");
                    }
                    "multi-mixed" => {
                        assert_eq!((app.tabs.len(), app.tabs[0].attempt), (4, 1), "the ended one waits");
                        assert!(!app.tabs[0].connected());
                        assert!(lines[1..3].iter().all(|l| l == &["ls r"]), "typing goes on in the others");
                        assert!(lines[3].is_empty());
                    }
                    "four" => {
                        assert_eq!(app.layout, Layout::Four);
                        assert_eq!(lines.iter().filter(|l| !l.is_empty()).count(), 1, "only the active one");
                    }
                    "mouse" => {
                        assert_eq!(app.active_id(), Some(1), "the first tab was clicked");
                        assert_eq!(app.tabs[2].files.path_text, "/home/ana/fotos", "two clicks entered the folder");
                        assert_eq!(lines[0], ["uptime"], "typing goes to the clicked tab");
                    }
                    "local" => {
                        let (tab, saved) = (&app.tabs[0], app.vault.as_ref().unwrap().data.bookmarks.last().unwrap());
                        assert_eq!((saved.kind, saved.name.as_str()), (Kind::Terminal, "Meu computador"));
                        assert!(tab.connected() && tab.terminal.lock().unwrap().all_text().contains("projetos"));
                    }
                    "local-files" | "local-link" | "local-change" => {
                        let files = &app.tabs[0].files;
                        let names: Vec<_> = files.entries.iter().map(|e| e.name.as_str()).collect();
                        let wanted: (&str, &[&str]) = match scene.as_str() {
                            "local-files" => ("/", &["etc", "usr"]),
                            "local-link" => ("/usr/bin", &["env"]),
                            _ => ("/tmp/mao-sshclient-cena", &["nova", "pasta", "c?d ação.txt"]),
                        };
                        assert_eq!(files.path_text, wanted.0, "{:?}", files.unavailable);
                        assert!(wanted.1.iter().all(|w| names.contains(w)) && !names.contains(&"atalho"), "{names:?}");
                    }
                    "local-other" => assert!(!app.tabs[1].connected()),
                    "name" => {
                        let v = app.vault.as_ref().unwrap();
                        assert_eq!(app.tabs[0].title(), "Loja virtual");
                        assert!(v.data.bookmarks.iter().any(|b| b.name == "Loja virtual" && b.password == "certa"));
                    }
                    "rename" => {
                        assert_eq!(app.tabs[0].title(), "Site principal novo");
                        app.save_vault();
                        let again = Vault::open(app.vault.as_ref().unwrap().path(), "Pratica-123").unwrap();
                        assert_eq!(again.bookmark(1).unwrap().name, "Site principal", "the vault didn't change");
                        assert_eq!(app.vault.as_ref().unwrap().bookmark(1).unwrap().name, "Site principal");
                    }
                    "tab-color" => {
                        assert!(app.tabs[0].color.is_some() && app.tabs[1].color.is_none(), "only the clicked tab");
                    }
                    "rename-saved" => {
                        let titles: Vec<_> = app.tabs.iter().map(|t| t.title()).collect();
                        assert_eq!(titles, ["Só aqui", "Site principal novo"]);
                        assert_eq!(app.vault.as_ref().unwrap().bookmark(1).unwrap().name, "Site principal novo");
                    }
                    "tabs" | "tabs-split" | "tabs-multi" => {
                        let order: Vec<_> = app.tabs.iter().map(|t| t.id).collect();
                        assert_eq!(order, [2, 3, 1, 4], "the first one went to the third place");
                        let typed = lines.iter().filter(|l| *l == &["uptime"]).count();
                        assert_eq!(typed, if app.multi { 4 } else { 1 }, "the keyboard is still in the terminal");
                    }
                    "key" => {
                        let v = app.vault.as_ref().unwrap();
                        let new = v.data.bookmarks.iter().find(|b| b.name == "Loja").expect("it was saved");
                        assert_eq!(new.key_text, v.bookmark(1).unwrap().key_text, "the picked key");
                        assert!(new.password.is_empty() && app.tabs[0].connected(), "it signed in with the key alone");
                    }
                    "key-edit" => {
                        let v = Vault::open(app.vault.as_ref().unwrap().path(), "Pratica-123").unwrap();
                        assert_eq!(v.bookmark(2).unwrap().key_text, v.bookmark(3).unwrap().key_text, "kept on disk");
                    }
                    "company-in" => {
                        assert_eq!(app.company.servers.len(), 4);
                        assert!(app.tabs[0].connected() && app.tabs[0].title() == "Estoque");
                        let saved = Vault::open(app.vault.as_ref().unwrap().path(), "Pratica-123").unwrap();
                        assert_eq!(saved.data.bookmarks.len(), 4, "the company's servers aren't kept");
                    }
                    "company-lock" => {
                        assert!(app.company.session.is_none() && app.company.servers.is_empty());
                        assert!(company.state.lock().unwrap().tokens.is_empty(), "the Vault ended it");
                        assert!(app.tabs[0].connected(), "the terminal goes on");
                    }
                    "record" => {
                        let mut files: Vec<_> = std::fs::read_dir(&logs).unwrap().map(|f| f.unwrap().path()).collect();
                        files.sort();
                        assert_eq!(files.len(), 2);
                        let name = files[1].file_name().unwrap().to_str().unwrap();
                        assert!(name.starts_with("Site reserva-20") && name.ends_with(".log"), "{name}");
                        let text = std::fs::read_to_string(&files[1]).unwrap();
                        println!("{text}");
                        assert!(text.contains("ana@web-2:~$ uptime\n 10:42:17 up 41 days") && !text.contains("projetos"));
                    }
                    "import-done" => {
                        let v = Vault::open(app.vault.as_ref().unwrap().path(), "Pratica-123").unwrap();
                        assert!(v.data.bookmarks.iter().any(|b| b.name == "Vindo do outro") && v.data.bookmarks.len() == 5);
                    }
                    "space" => assert!(app.tabs.len() == 1 && app.tabs[0].connected(), "only the ended one closed"),
                    "again" => assert!(app.tabs[0].connected() && app.tabs[0].attempt == 2),
                    _ => {}
                }
            }
            _ => {}
        }
    }));
}
