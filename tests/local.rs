//! Terminals of this computer, with a real program inside: `sh` on Linux and Mac, `cmd` on Windows.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use mao_sshclient::local::{self, Program};
use mao_sshclient::ssh::{Command, Emit, Event, Target};
use mao_sshclient::term::Terminal;
use mao_sshclient::vault::{Bookmark, Kind};
use tokio::sync::mpsc;

struct Local {
    terminal: Arc<Mutex<Terminal>>,
    send: mpsc::UnboundedSender<Command>,
    result: tokio::task::JoinHandle<anyhow::Result<()>>,
}

fn target(command: &str) -> Target {
    let bookmark = Bookmark { kind: Kind::local(), command: command.into(), ..Default::default() };
    Target { bookmark, jump: None, known: Vec::new(), keepalive: false, company: None, record: None }
}

fn shell() -> Program {
    let (name, args): (&str, &[&str]) = if cfg!(windows) { ("cmd.exe", &["/Q", "/K"]) } else { ("/bin/sh", &[]) };
    Program { shell: Some((name.into(), args.iter().map(|a| a.to_string()).collect())), folder: Some(std::env::temp_dir()) }
}

fn open(program: Program, command: &str) -> Local {
    let terminal = Arc::new(Mutex::new(Terminal::new(80, 24, 5000)));
    let (send, commands) = mpsc::unbounded_channel();
    // The terminal answers what the program asks it, as in the window.
    let reply = send.clone();
    let outbox = terminal.lock().unwrap().outbox.clone();
    outbox.lock().unwrap().reply = Some(Box::new(move |bytes| drop(reply.send(Command::Input(bytes)))));
    let emit: Emit = Arc::new(|_: Event| {});
    let (t, target) = (terminal.clone(), target(command));
    let result = tokio::spawn(async move { local::drive(program, &target, t, commands, &emit).await });
    Local { terminal, send, result }
}

impl Local {
    fn text(&self) -> String {
        self.terminal.lock().unwrap().all_text()
    }

    fn line(&self, text: &str) {
        self.send.send(Command::Input(format!("{text}\r").into_bytes())).ok();
    }

    async fn sees(&self, wanted: &str) {
        let start = Instant::now();
        while !self.text().contains(wanted) {
            assert!(start.elapsed() < Duration::from_secs(20), "no “{wanted}” in:\n{}", self.text());
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    async fn end(self) -> anyhow::Result<()> {
        tokio::time::timeout(Duration::from_secs(20), self.result).await.expect("it ends").unwrap()
    }
}

#[tokio::test]
async fn runs_a_program_until_it_exits() {
    // Written so that the command as typed isn't what is looked for.
    let t = open(shell(), if cfg!(windows) { "echo ini^cio" } else { "echo ini''cio" });
    t.sees("inicio").await;
    t.line(if cfg!(windows) { "echo ou^tro" } else { "echo ou''tro" });
    t.sees("outro").await;
    t.line("exit");
    t.end().await.unwrap();
}

#[tokio::test]
async fn keeps_the_last_words() {
    let t = open(shell(), if cfg!(windows) { "echo ultima^s & exit" } else { "echo ultima''s; exit" });
    let terminal = t.terminal.clone();
    t.end().await.unwrap();
    let text = terminal.lock().unwrap().all_text();
    assert!(text.contains("ultimas"), "{text}");
}

#[tokio::test]
async fn closes_with_a_program_running() {
    let t = open(shell(), if cfg!(windows) { "echo cor^rendo & ping -n 60 127.0.0.1 > nul" } else { "echo cor''rendo; sleep 60" });
    t.sees("correndo").await;
    let start = Instant::now();
    t.send.send(Command::Close).unwrap();
    t.end().await.unwrap();
    assert!(start.elapsed() < Duration::from_secs(2));
}

#[tokio::test]
async fn a_missing_program_says_so() {
    let missing = Program { shell: Some(("nao-existe-mesmo".into(), Vec::new())), folder: None };
    let why = open(missing, "").end().await.unwrap_err();
    assert!(format!("{why:#}").contains("nao-existe-mesmo"), "{why:#}");
}

#[cfg(unix)]
mod unix {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[tokio::test]
    async fn follows_the_window_size() {
        let t = open(shell(), "stty size");
        t.sees("24 80").await;
        t.terminal.lock().unwrap().resize(101, 33);
        t.send.send(Command::Resize(101, 33)).unwrap();
        t.line("stty size");
        t.sees("33 101").await;
    }

    #[tokio::test]
    async fn a_long_paste_arrives_whole() {
        let file = std::env::temp_dir().join(format!("mao-sshclient-test-{:x}", rand::random::<u64>()));
        // Raw: what is typed isn't kept in lines, and nothing is echoed.
        let t = open(shell(), &format!("stty raw -echo; echo pron''to; head -c 300000 > {}; stty sane; echo che''gou", file.display()));
        t.sees("pronto").await;
        let sent: Vec<u8> = (0..300_000).map(|i| b'a' + (i % 23) as u8).collect();
        t.send.send(Command::Input(sent.clone())).unwrap();
        t.sees("chegou").await;
        let arrived = std::fs::read(&file).unwrap();
        std::fs::remove_file(&file).ok();
        assert!(arrived == sent, "{} bytes arrived", arrived.len());
    }

    #[tokio::test]
    async fn ctrl_c_stops_a_flood() {
        let t = open(shell(), "yes inundando");
        t.sees("inundando").await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        t.send.send(Command::Input(vec![3])).unwrap();
        t.line("echo sal''vo");
        t.sees("salvo").await;
    }

    #[tokio::test]
    async fn tells_the_end_once_and_kills_what_was_left() {
        let closed = Arc::new(AtomicUsize::new(0));
        let count = closed.clone();
        let emit: Emit = Arc::new(move |e| {
            if let Event::Closed(why) = e {
                assert_eq!(why, None);
                count.fetch_add(1, Ordering::SeqCst);
            }
        });
        let terminal = Arc::new(Mutex::new(Terminal::new(80, 24, 100)));
        let (send, commands) = mpsc::unbounded_channel();
        let run = tokio::spawn(local::run(target("echo pid=$$."), terminal.clone(), commands, emit));
        let start = Instant::now();
        let pid = loop {
            let text = terminal.lock().unwrap().all_text();
            let found = text.split("pid=").skip(1).find_map(|t| t.split('.').next()?.parse::<u32>().ok());
            if let Some(pid) = found {
                break pid;
            }
            assert!(start.elapsed() < Duration::from_secs(20), "{text}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        };
        send.send(Command::Close).unwrap();
        run.await.unwrap();
        assert_eq!(closed.load(Ordering::SeqCst), 1);
        let alive = || std::process::Command::new("kill").args(["-0", &pid.to_string()]).output().unwrap().status.success();
        while alive() {
            assert!(start.elapsed() < Duration::from_secs(20), "the shell is still running");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}
