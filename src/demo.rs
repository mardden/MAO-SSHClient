//! Development only (`--features devtools`): opens the program with practice servers that run
//! inside it, and drives it with real key presses, to look at every screen without any real host.

#[allow(dead_code)]
#[path = "../tests/support/server.rs"]
mod server;
#[allow(dead_code)]
#[path = "../tests/support/hashi.rs"]
mod hashi;

use std::path::PathBuf;

use eframe::egui::{self, Event, Key, Modifiers};
use mao_sshclient::app::{Action, App, Layout, Side};
use mao_sshclient::vault::{AuthKind, Bookmark, KnownHost, Vault};
use server::{start, Login, TestServer};

fn press(raw: &mut egui::RawInput, key: Key, modifiers: Modifiers) {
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
            ("columns" | "rows" | "four" | "multi" | "empty", 5) => open(app, if scene == "empty" { 1 } else { 4 }),
            ("columns", 50) => press(raw, Key::Num2, ctrl_alt),
            ("rows", 50) => press(raw, Key::Num3, ctrl_alt),
            ("four" | "empty", 50) => press(raw, Key::Num4, ctrl_alt),
            ("multi", 50) => app.act(ctx, Action::Multi),
            ("multi", 55) => app.tabs[3].multi = false,
            ("multi", 60) => type_line(raw, "uptime"),
            ("four", 60) => type_line(raw, "uptime"),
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
            // An already saved session gets another name.
            ("rename", 5) => open(app, 1),
            ("rename", 50) => press(raw, Key::F2, Modifiers::CTRL),
            ("rename", 60) => type_line(raw, " novo"),
            // A new session that signs in with a key picked from the vault.
            ("key" | "key-list", 5) => app.act(ctx, Action::NewSession),
            ("key" | "key-list", 20) => raw.events.push(Event::Text("Loja".into())),
            ("key" | "key-list", 24 | 25) => mouse(raw, 520.0, 317.0, frame == 24),
            ("key" | "key-list", 28) => raw.events.push(Event::Text("127.0.0.1".into())),
            ("key" | "key-list", 32 | 33) => mouse(raw, 540.0, 382.0, frame == 32),
            ("key" | "key-list", 40 | 41) => mouse(raw, 714.0, 300.0, frame == 40),
            ("key" | "key-list", 44) => press(raw, Key::A, Modifiers::COMMAND),
            ("key" | "key-list", 46) => raw.events.push(Event::Text(servers[0].port.to_string())),
            ("key" | "key-list", 50 | 51) => mouse(raw, 520.0, 333.0, frame == 50),
            ("key" | "key-list", 54) => raw.events.push(Event::Text("ana".into())),
            ("key" | "key-list", 60 | 61) => mouse(raw, 500.0, 398.0, frame == 60),
            ("key", 70 | 71) => mouse(raw, 500.0, 460.0, frame == 70),
            ("key", 80 | 81) => mouse(raw, 744.0, 539.0, frame == 80),
            // A saved session changes to another key of the vault.
            ("key-edit", 5) => {
                app.vault.as_mut().unwrap().data.bookmarks[1].auth = AuthKind::Key;
                app.act(ctx, Action::Edit(2));
            }
            ("key-edit", 40 | 41) => mouse(raw, 500.0, 398.0, frame == 40),
            ("key-edit", 60 | 61) => mouse(raw, 500.0, 430.0, frame == 60),
            ("key-edit", 80 | 81) => mouse(raw, 640.0, 539.0, frame == 80),
            // The company's Vault: the form, a wrong password, and all the way to a terminal.
            ("company", 5) => mouse(raw, 210.0, 28.0, true),
            ("company", 6) => mouse(raw, 210.0, 28.0, false),
            ("company", 20) => raw.events.push(Event::Text("vault.exemplo:8200".into())),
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
                    "four" => {
                        assert_eq!(app.layout, Layout::Four);
                        assert_eq!(lines.iter().filter(|l| !l.is_empty()).count(), 1, "only the active one");
                    }
                    "mouse" => {
                        assert_eq!(app.active_id(), Some(1), "the first tab was clicked");
                        assert_eq!(app.tabs[2].files.path_text, "/home/ana/fotos", "two clicks entered the folder");
                        assert_eq!(lines[0], ["uptime"], "typing goes to the clicked tab");
                    }
                    "name" => {
                        let v = app.vault.as_ref().unwrap();
                        assert_eq!(app.tabs[0].title(), "Loja virtual");
                        assert!(v.data.bookmarks.iter().any(|b| b.name == "Loja virtual" && b.password == "certa"));
                    }
                    "rename" => {
                        assert_eq!(app.tabs[0].title(), "Site principal novo");
                        let again = Vault::open(app.vault.as_ref().unwrap().path(), "Pratica-123").unwrap();
                        assert_eq!(again.bookmark(1).unwrap().name, "Site principal novo", "kept on disk");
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
