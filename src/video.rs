//! Development only: plays the README's video (`--demo video`) and writes each picture of it.
//! Everything is done with a mouse and a keyboard, on practice servers that run inside the program;
//! `tools/demo_video.py` runs this and joins the pictures, the pointer and the captions.

use std::collections::VecDeque;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use eframe::egui::{self, Event, Key, Modifiers, PointerButton, Pos2, Rect};
use mao_sshclient::app::{App, Layout};
use mao_sshclient::dialogs::Dialog;
use mao_sshclient::update::State;
use mao_sshclient::vault::{Bookmark, KnownHost};
use mao_sshclient::{tr, trf};

use crate::demo::{hashi, press, server};

/// Pictures in each second of the video.
const FPS: f64 = 15.0;
const MASTER: &str = "Exemplo-2026";

/// What is on the screen, by the names the program gives to screen readers.
#[derive(Default)]
struct Names(Arc<Mutex<Vec<(String, Rect)>>>);

impl egui::Plugin for Names {
    fn debug_name(&self) -> &'static str {
        "names"
    }

    fn output_hook(&mut self, _: &egui::Context, output: &mut egui::FullOutput) {
        let Some(update) = &output.platform_output.accesskit_update else { return };
        let named = update.nodes.iter().filter_map(|(_, n)| {
            let (b, name) = (n.bounds()?, n.label().or(n.value())?);
            Some((name.to_owned(), Rect::from_min_max(egui::pos2(b.x0 as f32, b.y0 as f32), egui::pos2(b.x1 as f32, b.y1 as f32))))
        });
        *self.0.lock().unwrap() = named.collect();
    }
}

/// Where to look for a name: the same one may be on a tab, in the list and over a terminal.
#[derive(Clone, Copy, Debug)]
enum Part {
    Ribbon,
    Tabs,
    Side,
    Center,
}

impl Part {
    fn has(self, p: Pos2) -> bool {
        match self {
            Part::Ribbon => p.y < 56.0,
            Part::Tabs => (56.0..86.0).contains(&p.y),
            Part::Side => p.y > 86.0 && p.x < 320.0,
            Part::Center => p.y > 86.0 && p.x > 320.0,
        }
    }
}

type Test = Box<dyn Fn(&App) -> bool>;
type Deed = Box<dyn FnOnce(&mut App)>;

enum Step {
    Caption(String),
    /// To the thing with this name; the last such one if `true`.
    Go(Part, String, bool),
    /// On the way: from, to, pictures done and in all.
    Glide(Pos2, Pos2, u32, u32),
    Button(PointerButton, bool),
    Type(VecDeque<char>, usize),
    Key(Key),
    Wait(u32),
    Until(&'static str, Test),
    Do(Deed),
    /// Pictures are kept or not: waiting for a pretend server isn't worth watching.
    Keep(bool),
}

#[derive(Default)]
struct Script(VecDeque<Step>);

impl Script {
    fn add(&mut self, step: Step) -> &mut Self {
        self.0.push_back(step);
        self
    }
    fn caption(&mut self, text: impl Into<String>) -> &mut Self {
        self.add(Step::Caption(text.into()))
    }
    fn wait(&mut self, pictures: u32) -> &mut Self {
        self.add(Step::Wait(pictures))
    }
    fn go(&mut self, part: Part, name: &str) -> &mut Self {
        self.add(Step::Go(part, name.into(), false))
    }
    fn tap(&mut self, button: PointerButton) -> &mut Self {
        self.add(Step::Button(button, true)).add(Step::Button(button, false))
    }
    fn click(&mut self, part: Part, name: &str) -> &mut Self {
        self.go(part, name).wait(2).tap(PointerButton::Primary).wait(4)
    }
    fn double_click(&mut self, part: Part, name: &str) -> &mut Self {
        self.go(part, name).wait(1).tap(PointerButton::Primary).tap(PointerButton::Primary)
    }
    fn write(&mut self, text: &str, each: usize) -> &mut Self {
        self.add(Step::Type(text.chars().collect(), each))
    }
    fn key(&mut self, key: Key) -> &mut Self {
        self.add(Step::Key(key))
    }
    fn until(&mut self, what: &'static str, test: impl Fn(&App) -> bool + 'static) -> &mut Self {
        self.add(Step::Until(what, Box::new(test)))
    }
}

fn screenplay(prepare: Deed, vault: String) -> Script {
    let mut s = Script::default();
    let real = vault;
    s.caption(tr!("Na primeira vez, crie o seu cofre criptografado", "The first time, create your encrypted vault"));
    s.wait(10).write(MASTER, 1).wait(2).key(Key::Enter).wait(2).write(MASTER, 2).wait(2);
    s.click(Part::Center, tr!("Criar cofre", "Create vault"));
    s.until("the vault opens", |a| a.vault.is_some()).wait(8);

    s.caption(tr!("Cadastre os seus servidores no cofre", "Add your servers to the vault")).wait(6);
    let folder = tr!("Produção", "Production");
    for (n, name, host) in [
        (1, tr!("Site principal", "Main website"), tr!("web-1.exemplo.com.br", "web-1.example.com")),
        (2, tr!("Banco de dados", "Database"), tr!("banco-1.exemplo.com.br", "db-1.example.com")),
    ] {
        s.click(Part::Ribbon, tr!("Nova sessão", "New session")).wait(3);
        // From field to field with Tab, over the ones that stay as they are. The second goes faster.
        s.wait(1).write(name, if n == 1 { 1 } else { 2 }).wait(3 - n);
        if n == 1 {
            // The pointer shows where; the keys do it, so the field after them is one Tab away.
            s.caption(tr!("Tipos de sessão: SSH, WSL no Windows, Terminal no Linux e no Mac", "Session types: SSH, WSL on Windows, Terminal on Linux and Mac"));
            s.go(Part::Center, "Terminal").key(Key::Tab).key(Key::Tab).key(Key::Space).wait(30);
            s.go(Part::Center, "SSH").key(Key::ArrowLeft).key(Key::Space).wait(8);
            s.key(Key::Tab);
            s.caption(tr!("Cadastre os seus servidores no cofre", "Add your servers to the vault"));
        } else {
            s.key(Key::Tab).key(Key::Tab);
        }
        for (tabs, text) in [(1, host), (2, "ana"), (4, "senha-secreta"), (2, folder)] {
            (0..tabs).for_each(|_| _ = s.key(Key::Tab));
            s.wait(1).write(text, if n == 1 && text.len() <= 14 { 1 } else { 2 }).wait(3 - n);
        }
        s.wait(4).click(Part::Center, tr!("Salvar", "Save"));
        s.until("the session is saved", move |a| a.dialogs.is_empty() && a.vault.as_ref().is_some_and(|v| v.data.bookmarks.len() == n as usize)).wait(12);
    }

    s.caption(tr!("Entre no HashiCorp Vault da empresa", "Sign in to the company's HashiCorp Vault"));
    s.wait(6).click(Part::Ribbon, "Vault").wait(5);
    s.write(tr!("https://vault.exemplo.com.br:8200", "https://vault.example.com:8200"), 2).wait(3);
    s.key(Key::Tab).wait(1).key(Key::Tab).write("ana", 1).wait(2).key(Key::Tab).write(hashi::PASSWORD, 2).wait(3);
    s.go(Part::Center, tr!("Entrar", "Sign in")).wait(4);
    // The addresses in the pictures are made up; the pretend servers and Vault are on this computer.
    s.add(Step::Keep(false));
    s.add(Step::Do(prepare)).add(Step::Do(Box::new(move |app| {
        if let Some(Dialog::Company(form)) = app.dialogs.front_mut() {
            form.point_to(&real);
        }
    })));
    s.key(Key::Enter).until("the company's list", |a| a.dialogs.is_empty() && a.company.servers.len() == 3).wait(2);
    s.add(Step::Keep(true)).wait(8);

    s.caption(tr!("Abra conexões do cofre e do Vault com dois cliques", "Open connections from both vaults with a double-click"));
    for (n, name) in [tr!("Site principal", "Main website"), tr!("Banco de dados", "Database"), tr!("Estoque", "Stock"), "Portal"].iter().enumerate() {
        s.double_click(Part::Side, name);
        s.until("it connects", move |a| a.tabs.len() == n + 1 && a.tabs[n].connected()).wait(8);
    }

    s.caption(tr!("Divida a tela em dois ou quatro terminais", "Split the screen into two or four terminals"));
    s.wait(4).click(Part::Ribbon, tr!("Dividir", "Split")).wait(8).click(Part::Center, tr!("Dois, lado a lado", "Two, side by side"));
    s.until("two terminals", |a| a.layout == Layout::Columns).wait(20);
    s.click(Part::Ribbon, tr!("Dividir", "Split")).wait(5).click(Part::Center, tr!("Quatro terminais", "Four terminals"));
    s.until("four terminals", |a| a.layout == Layout::Four).wait(10);
    // Only the terminal in use gets it, unlike in the next part.
    s.write("ls", 1).wait(2).key(Key::Enter).wait(18);

    s.caption(tr!("MultiCast: digite uma vez, em todos os terminais", "MultiCast: type once, in every terminal"));
    s.click(Part::Ribbon, "MultiCast").until("MultiCast", |a| a.multi).wait(18);
    s.write("uptime", 1).wait(2).key(Key::Enter).wait(24);

    s.caption(tr!("Remova uma sessão do MultiCast…", "Take a session out of MultiCast…"));
    s.add(Step::Go(Part::Center, tr!("Remover", "Remove").into(), true)).wait(3).tap(PointerButton::Primary);
    s.until("one leaves", |a| a.tabs.iter().any(|t| !t.in_multi)).wait(14);
    s.write("df -h", 1).key(Key::Enter).wait(14);
    s.caption(tr!("…e traga de volta quando quiser", "…and bring it back whenever you want"));
    s.click(Part::Center, tr!("Adicionar (1)", "Add (1)")).wait(4).click(Part::Center, "Portal");
    s.until("it returns", |a| a.tabs.iter().all(|t| t.in_multi)).wait(16);

    s.caption(tr!("Arraste as abas para mudar a ordem…", "Drag the tabs to change their order…"));
    s.wait(6).go(Part::Tabs, "Portal").wait(4).add(Step::Button(PointerButton::Primary, true)).wait(1);
    s.go(Part::Tabs, tr!("Banco de dados", "Database")).wait(3).add(Step::Button(PointerButton::Primary, false));
    s.until("the tab moved", |a| a.tabs[1].title() == "Portal").wait(12);
    s.caption(tr!("…e dê a cor que quiser", "…and give them the color you like"));
    for (tab, color) in [("Portal", tr!("Azul", "Blue")), (tr!("Banco de dados", "Database"), tr!("Vermelho", "Red"))] {
        s.go(Part::Tabs, tab).wait(1).tap(PointerButton::Secondary).wait(6);
        s.click(Part::Center, tr!("Cor da aba", "Tab color")).wait(4).click(Part::Center, color).wait(3);
    }
    s.until("the colors", |a| a.tabs.iter().filter(|t| t.color.is_some()).count() == 2).wait(10);

    s.caption(tr!("Navegue pelos arquivos do servidor (SFTP)", "Browse the server's files (SFTP)"));
    s.click(Part::Ribbon, tr!("Arquivos", "Files")).wait(14);
    s.double_click(Part::Side, tr!("projetos", "projects")).wait(22);

    s.caption(tr!("Veja nos Ajustes se há versão nova", "Look for a new version in Settings"));
    s.click(Part::Ribbon, tr!("Ajustes", "Settings")).wait(10);
    s.click(Part::Center, tr!("Verificar agora", "Check now"));
    s.until("the answer", |a| a.update == State::Current).wait(16);
    s.click(Part::Center, tr!("Fechar", "Close")).until("Settings close", |a| a.dialogs.is_empty()).wait(5);

    s.caption(tr!("Bloqueie a tela: as sessões continuam abertas", "Lock the screen: the sessions stay open"));
    s.click(Part::Ribbon, tr!("Bloquear", "Lock")).until("it locks", |a| a.vault.is_none()).wait(16);
    s.write(MASTER, 1).wait(3).click(Part::Center, tr!("Abrir", "Open"));
    s.until("it opens again", |a| a.vault.is_some() && a.tabs.iter().all(|t| t.connected())).wait(8);
    s.caption(trf!("MAO-SSHClient {} · Windows, Linux e Mac", "MAO-SSHClient {} · Windows, Linux and Mac", env!("CARGO_PKG_VERSION"))).wait(34);
    s
}

pub fn prepare(app: &mut App, ctx: &egui::Context) {
    let folder = PathBuf::from(std::env::var_os("VIDEO_FRAMES").expect("VIDEO_FRAMES: the folder for the pictures"));
    let base = folder.join("servers");
    let home = base.join("home/ana");
    let projects = home.join(tr!("projetos", "projects"));
    for dir in [projects.join("site"), projects.join("api"), home.join(tr!("fotos", "photos"))] {
        std::fs::create_dir_all(dir).unwrap();
    }
    let file = |path: PathBuf, size| std::fs::File::create(path).unwrap().set_len(size).unwrap();
    file(home.join("backup.sh"), 1_840);
    file(home.join(tr!("leia-me.txt", "readme.txt")), 612);
    file(home.join(tr!("banco.sql.gz", "database.sql.gz")), 48_300_112);
    file(home.join(tr!("relatório.pdf", "report.pdf")), 903_400);
    file(projects.join("docker-compose.yml"), 2_310);
    file(projects.join("deploy.sh"), 964);
    file(projects.join(tr!("notas.md", "notes.md")), 5_120);

    let company = app.runtime.block_on(hashi::start());
    let login = server::Login { authority: Some(company.ca.clone()), password: Some("certa".into()), english: mao_sshclient::i18n::is_en(), ..Default::default() };
    let shells = ["web-1", tr!("banco-1", "db-1"), tr!("estoque", "stock"), "portal"];
    let servers: Vec<_> = app.runtime.block_on(async {
        let mut all = Vec::new();
        for name in shells {
            all.push(server::start(base.clone(), login.clone(), name).await);
        }
        all
    });
    let shop = tr!("Loja", "Shop");
    company.state.lock().unwrap().servers = [("Portal".to_owned(), 3), (format!("{shop}/{}", tr!("Estoque", "Stock")), 2), (format!("{shop}/{}", tr!("Pedidos", "Orders")), 0)]
        .map(|(name, n)| (format!("mao-sshclient/{name}"), Some(serde_json::json!({ "host": "127.0.0.1", "port": servers[n].port, "user": "ana" }))))
        .to_vec();

    // The newest version is this one, says a pretend page of releases.
    let github = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    app.releases = format!("http://{}/releases", github.local_addr().unwrap());
    std::thread::spawn(move || {
        use std::io::Read;
        for mut c in github.incoming().flatten() {
            c.read(&mut [0; 4096]).ok();
            write!(c, "HTTP/1.1 302 Found\r\nLocation: /releases/tag/v{}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n", env!("CARGO_PKG_VERSION")).ok();
        }
    });

    let known: Vec<_> = servers.iter().map(|s| KnownHost { host: "127.0.0.1".into(), port: s.port, key: s.key.clone() }).collect();
    let saved = [(tr!("Site principal", "Main website"), 0), (tr!("Banco de dados", "Database"), 1)].map(|(name, n)| Bookmark {
        name: name.into(),
        folder: tr!("Produção", "Production").into(),
        host: "127.0.0.1".into(),
        port: servers[n].port,
        user: "ana".into(),
        password: "certa".into(),
        ..Default::default()
    });
    let fill = Box::new(move |app: &mut App| {
        let vault = app.vault.as_mut().expect("created at the start");
        vault.data.known_hosts = known;
        // The ones typed in the video had made-up addresses.
        for (typed, real) in vault.data.bookmarks.iter_mut().zip(saved) {
            assert_eq!((&typed.name, &typed.folder, &typed.user), (&real.name, &real.folder, &real.user), "every field got its text");
            *typed = Bookmark { id: typed.id, ..real };
        }
        // Settings shows this folder: never the real one, which has the person's name.
        app.settings.record_folder = "/home/ana/MAO-SSHClient/logs".into();
        app.save_vault();
    });

    let names = Names::default();
    let seen = names.0.clone();
    ctx.enable_accesskit();
    ctx.add_plugin(names);
    let mut script = screenplay(fill, company.address.clone());
    let mut log = std::fs::File::create(folder.join("log.jsonl")).unwrap();
    let (written, mut asked) = (Arc::new(AtomicUsize::new(0)), 0usize);
    let (mut at, mut down, mut keep) = (egui::pos2(700.0, 640.0), false, true);
    let (mut caption, mut stuck, mut clock) = (String::new(), 0u32, 0.0f64);

    app.script = Some(Box::new(move |app, ctx, raw, _| {
        // The practice servers live as long as this script.
        let _ = (&servers, &company);
        // A clock of its own, so the video has the same pace on any computer; and nobody's real mouse.
        clock += 1.0 / FPS;
        raw.time = Some(clock);
        raw.predicted_dt = 1.0 / FPS as f32;
        raw.focused = true;
        raw.events.clear();
        ctx.request_repaint();

        // Steps that take no time run on, up to one that needs a picture.
        while let Some(step) = script.0.pop_front() {
            match step {
                Step::Caption(text) => caption = text,
                Step::Keep(on) => keep = on,
                Step::Do(deed) => deed(app),
                Step::Go(part, name, last) => {
                    let seen = seen.lock().unwrap();
                    // Long rows are pointed at near their start, where the words are.
                    let aim = |r: &Rect| egui::pos2(r.center().x.min(r.left() + 90.0), r.center().y);
                    let inside = |r: &Rect| part.has(aim(r));
                    let exact = seen.iter().filter(|(n, r)| *n == name && inside(r));
                    // Many labels start with an icon.
                    let close = seen.iter().filter(|(n, r)| n.contains(&name) && inside(r));
                    let mut found: Vec<Rect> = exact.map(|(_, r)| *r).collect();
                    if found.is_empty() {
                        found = close.map(|(_, r)| *r).collect();
                    }
                    // In reading order; the program lists them in any order.
                    found.sort_by(|a, b| (a.top(), a.left()).partial_cmp(&(b.top(), b.left())).expect("numbers"));
                    let one = if last { found.last() } else { found.first() };
                    let Some(rect) = one else {
                        stuck += 1;
                        assert!(stuck < 300, "{name:?} is not in {part:?}: {seen:#?}");
                        script.0.push_front(Step::Go(part, name, last));
                        break;
                    };
                    stuck = 0;
                    let to = aim(rect);
                    let pictures = (at.distance(to) / 70.0).clamp(4.0, 10.0) as u32;
                    script.0.push_front(Step::Glide(at, to, 0, pictures));
                }
                Step::Glide(from, to, n, all) => {
                    let t = (n + 1) as f32 / all as f32;
                    at = from + (to - from) * (t * t * (3.0 - 2.0 * t));
                    raw.events.push(Event::PointerMoved(at));
                    if n + 1 < all {
                        script.0.push_front(Step::Glide(from, to, n + 1, all));
                    }
                    break;
                }
                Step::Button(button, pressed) => {
                    down = pressed;
                    raw.events.push(Event::PointerButton { pos: at, button, pressed, modifiers: Modifiers::NONE });
                    break;
                }
                Step::Type(mut text, each) => {
                    for c in text.drain(..each.min(text.len())) {
                        raw.events.push(Event::Text(c.to_string()));
                    }
                    if !text.is_empty() {
                        script.0.push_front(Step::Type(text, each));
                    }
                    break;
                }
                Step::Key(key) => {
                    press(raw, key, Modifiers::NONE);
                    break;
                }
                Step::Wait(n) => {
                    if n > 1 {
                        script.0.push_front(Step::Wait(n - 1));
                    }
                    break;
                }
                Step::Until(what, test) => {
                    if test(app) {
                        stuck = 0;
                        continue;
                    }
                    stuck += 1;
                    assert!(stuck < 900, "still waiting: {what}");
                    script.0.push_front(Step::Until(what, test));
                    break;
                }
            }
        }
        if script.0.is_empty() {
            if written.load(Ordering::Acquire) == asked {
                println!("{asked} pictures");
                std::process::exit(0);
            }
        } else if keep {
            let line = serde_json::json!({ "x": at.x, "y": at.y, "down": down, "caption": caption });
            writeln!(log, "{line}").unwrap();
            let (path, written) = (folder.join(format!("{asked:05}.png")), written.clone());
            asked += 1;
            ctx.request_screenshot(move |picture| {
                mao_sshclient::app::save_png(&path, &picture).expect("the picture is written");
                written.fetch_add(1, Ordering::Release);
            });
        }
    }));
}
