//! The file browser over the files of this computer.
#![cfg(unix)]

use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use mao_sshclient::local;
use mao_sshclient::localfs::{self, to_bytes, Place};
use mao_sshclient::sftp::{self, Entry, Overwrite, RemotePath, SftpCommand, SftpEvent, TransferState};
use mao_sshclient::ssh::{Command, Event, Target};
use mao_sshclient::term::Terminal;
use mao_sshclient::vault::{Bookmark, Kind};
use tokio::sync::mpsc;

/// A temporary folder that disappears with the test, by its real path.
struct Temp(PathBuf);

impl Temp {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("mao-sshclient-test-{:x}", rand::random::<u64>()));
        std::fs::create_dir_all(dir.join("casa/projetos/site")).unwrap();
        std::fs::create_dir_all(dir.join("fora")).unwrap();
        let dir = std::fs::canonicalize(dir).unwrap();
        std::fs::write(dir.join("casa/leia-me.txt"), "olá\n").unwrap();
        std::fs::write(dir.join("casa/projetos/site/índice.html"), "<h1>oi</h1>").unwrap();
        symlink(dir.join("casa/projetos"), dir.join("casa/atalho")).unwrap();
        symlink("/nao/existe", dir.join("casa/morto")).unwrap();
        Self(dir)
    }
    fn at(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).ok();
    }
}

struct Browser {
    send: mpsc::UnboundedSender<SftpCommand>,
    events: mpsc::UnboundedReceiver<SftpEvent>,
}

/// `linux`: the way of the WSL, with this system's own root standing for what Windows would show.
async fn browse(temp: &Temp, linux: bool) -> Browser {
    let home = to_bytes(&temp.at("casa"));
    let ask = |text: &str| {
        let out = std::process::Command::new("sh").args(["-c", text]).output().unwrap();
        out.status.success().then(|| String::from_utf8(out.stdout).unwrap())
    };
    let linux = linux.then(|| (PathBuf::from("/"), Box::new(ask) as Box<dyn Fn(&str) -> Option<String> + Send>));
    let client = sftp::open(localfs::start(Place { home, linux }).unwrap()).await.unwrap();
    let (send, commands) = mpsc::unbounded_channel();
    let (events_in, events) = mpsc::unbounded_channel();
    tokio::spawn(sftp::serve(client, String::new(), true, commands, Arc::new(move |e| drop(events_in.send(e)))));
    Browser { send, events }
}

impl Browser {
    async fn next(&mut self) -> SftpEvent {
        loop {
            let e = tokio::time::timeout(Duration::from_secs(20), self.events.recv()).await.expect("an answer").expect("open");
            if !matches!(e, SftpEvent::Progress) {
                return e;
            }
        }
    }

    async fn listing(&mut self) -> (String, Vec<Entry>) {
        match self.next().await {
            SftpEvent::Listing { path, entries } => (path.to_string(), entries),
            SftpEvent::Failed(why) => panic!("{why}"),
            _ => panic!("expected a listing"),
        }
    }

    async fn list(&mut self, path: RemotePath) -> (String, Vec<Entry>) {
        self.send.send(SftpCommand::List(path)).unwrap();
        self.listing().await
    }

    async fn changed(&mut self) {
        match self.next().await {
            SftpEvent::Changed(_) => {}
            SftpEvent::Failed(why) => panic!("{why}"),
            _ => panic!("expected a change"),
        }
    }

    /// Waits for a transfer, saying yes to what it asks.
    async fn transfer(&mut self, command: SftpCommand) -> bool {
        self.send.send(command).unwrap();
        let SftpEvent::Started(t) = self.next().await else { panic!("expected a transfer") };
        let mut asked = false;
        while t.active() {
            match tokio::time::timeout(Duration::from_millis(20), self.events.recv()).await {
                Ok(Some(SftpEvent::Conflict(c))) => {
                    asked = true;
                    c.answer.send(Overwrite::Yes).unwrap();
                }
                Ok(Some(SftpEvent::Failed(why))) => panic!("{why}"),
                _ => {}
            }
        }
        assert_eq!(t.state(), TransferState::Done);
        assert_eq!(t.done.load(Ordering::Relaxed), t.total.load(Ordering::Relaxed));
        asked
    }
}

fn names(entries: &[Entry]) -> Vec<&str> {
    entries.iter().map(|e| e.name.as_str()).collect()
}

fn text(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap()
}

async fn everything(linux: bool) {
    let temp = Temp::new();
    let at = |name: &str| to_bytes(&temp.at(name));
    let mut b = browse(&temp, linux).await;

    let (path, entries) = b.listing().await;
    assert_eq!(path, temp.at("casa").to_str().unwrap());
    assert_eq!(names(&entries), ["projetos", "atalho", "leia-me.txt", "morto"]);
    assert!(entries[0].is_dir && entries[1].is_link && entries[2].size == 5);
    assert_eq!(entries[2].access.is_empty(), linux, "nothing is said of what isn't known");

    // Through a link, the browser shows the real folder.
    b.send.send(SftpCommand::Enter(at("casa/atalho"))).unwrap();
    let (path, entries) = b.listing().await;
    assert_eq!((path.as_str(), names(&entries)), (temp.at("casa/projetos").to_str().unwrap(), vec!["site"]));
    assert_eq!(b.list("~/projetos/../projetos/site".into()).await.0, temp.at("casa/projetos/site").to_str().unwrap());
    for lost in [at("casa/morto"), at("casa/nada")] {
        b.send.send(SftpCommand::List(lost)).unwrap();
        assert!(matches!(b.next().await, SftpEvent::Failed(_)));
    }

    b.send.send(SftpCommand::NewFolder(at("casa/nova pasta"))).unwrap();
    b.changed().await;
    b.send.send(SftpCommand::Rename(at("casa/nova pasta"), at("casa/it's"))).unwrap();
    b.changed().await;
    b.send.send(SftpCommand::NewFile(at("casa/it's/vazio"))).unwrap();
    b.changed().await;
    assert_eq!(text(&temp.at("casa/it's/vazio")), "");

    // Out and in, whole folders too.
    b.transfer(SftpCommand::Download { files: vec![at("casa/projetos")], to: temp.at("fora"), keep_dates: true }).await;
    assert_eq!(text(&temp.at("fora/projetos/site/índice.html")), "<h1>oi</h1>");
    b.transfer(SftpCommand::Upload { files: vec![temp.at("fora/projetos")], to: at("casa/it's"), keep_dates: true }).await;
    b.changed().await;
    assert_eq!(text(&temp.at("casa/it's/projetos/site/índice.html")), "<h1>oi</h1>");

    // Links go away, never what they lead to.
    b.send.send(SftpCommand::Delete(vec![at("casa/atalho"), at("casa/morto"), at("casa/it's")])).unwrap();
    b.changed().await;
    let (_, entries) = b.list(at("casa")).await;
    assert_eq!(names(&entries), ["projetos", "leia-me.txt"]);
    assert!(temp.at("casa/projetos/site/índice.html").exists());
}

#[tokio::test]
async fn browses_and_changes_the_files_of_this_computer() {
    everything(false).await;
}

/// Only where the scripts meet the same tools as in the WSL: the Mac's `readlink` has no `-e`.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn browses_and_changes_the_files_the_way_of_the_wsl() {
    everything(true).await;
}

#[tokio::test]
async fn a_file_sent_over_itself_is_not_lost() {
    let temp = Temp::new();
    let mut b = browse(&temp, false).await;
    b.listing().await;
    let (file, home) = (temp.at("casa/leia-me.txt"), to_bytes(&temp.at("casa")));
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o750)).unwrap();
    assert!(b.transfer(SftpCommand::Upload { files: vec![file.clone()], to: home.clone(), keep_dates: true }).await, "it asks");
    b.changed().await;
    assert_eq!(text(&file), "olá\n");
    assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o750);
    assert!(b.transfer(SftpCommand::Download { files: vec![to_bytes(&file)], to: temp.at("casa"), keep_dates: true }).await);
    assert_eq!(text(&file), "olá\n");
}

#[tokio::test]
async fn a_big_folder_is_listed_whole() {
    let temp = Temp::new();
    for n in 0..3000 {
        std::fs::write(temp.at("fora").join(format!("arquivo com um nome comprido, numero {n:05}")), "").unwrap();
    }
    let mut b = browse(&temp, false).await;
    b.listing().await;
    assert_eq!(b.list(to_bytes(&temp.at("fora"))).await.1.len(), 3000);
}

/// The whole session: a real shell, its files beside it, and the browser going where the shell goes.
#[tokio::test(flavor = "multi_thread")]
async fn the_browser_follows_the_terminal() {
    let temp = Temp::new();
    let folder = temp.at("casa").to_str().unwrap().to_owned();
    let bookmark = Bookmark { kind: Kind::Terminal, remote_dir: folder.clone(), ..Default::default() };
    let target = Target { bookmark, jump: None, known: Vec::new(), keepalive: false, company: None, record: None };
    let (send, commands) = mpsc::unbounded_channel();
    let (events_in, mut events) = mpsc::unbounded_channel();
    let program = local::Program { shell: Some(("/bin/sh".into(), Vec::new())), folder: Some(folder.clone().into()) };
    let emit: mao_sshclient::ssh::Emit = Arc::new(move |e| drop(events_in.send(e)));
    let terminal = Arc::new(Mutex::new(Terminal::new(80, 24, 100)));
    let run = tokio::spawn(async move { local::drive(program, &target, terminal, commands, &emit).await });
    let (mut listed, mut followed) = (false, Vec::new());
    let wait = async {
        while !(listed && followed.len() == 2) {
            match events.recv().await.expect("still open") {
                Event::Connected => send.send(Command::FollowFolder(true)).unwrap(),
                Event::Sftp(SftpEvent::Listing { path, .. }) => {
                    assert_eq!(path.to_string(), folder);
                    listed = true;
                }
                Event::Folder(f) => {
                    followed.push(f);
                    send.send(Command::Input(b"cd projetos\r".to_vec())).unwrap();
                }
                _ => {}
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(20), wait).await.expect("the browser follows");
    assert_eq!(followed, [folder.clone(), format!("{folder}/projetos")]);
    send.send(Command::Close).unwrap();
    run.await.unwrap().unwrap();
}
