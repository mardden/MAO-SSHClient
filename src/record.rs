//! Keeps what a session shows in a text file: name-YYYYMMDD-HHMMSS.log.
//!
//! The server sends colours, corrections and cursor movements mixed with the text. The file gets
//! the lines as they ended up on the screen, without those codes. Full-screen programs (editors,
//! monitors) draw on a separate screen, which is left out.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::mpsc;

use alacritty_terminal::vte::{Params, Parser, Perform};

/// A line that never ends is written in pieces of this size.
const MAX_LINE: usize = 64 * 1024;

/// Where a session's output goes, and the name it has there.
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub folder: PathBuf,
    pub name: String,
}

/// The folder used until the person chooses another.
pub fn usual_folder() -> PathBuf {
    let documents = dirs::document_dir().or_else(dirs::home_dir).unwrap_or_else(std::env::temp_dir);
    let folder = documents.join("MAO-SSHClient").join("logs");
    // Before the new name the logs went to "Rusty SSH": they keep going there, all in one place.
    let old = documents.join("Rusty SSH").join("logs");
    if !folder.exists() && old.is_dir() {
        return old;
    }
    folder
}

/// The folder that was typed, when this computer can have it: a vault may come from another system.
pub fn folder(typed: &str) -> Option<PathBuf> {
    let typed = typed.trim();
    if typed.is_empty() {
        return Some(usual_folder());
    }
    let path = match typed.strip_prefix("~/") {
        Some(rest) => dirs::home_dir()?.join(rest),
        None => PathBuf::from(typed),
    };
    path.is_absolute().then_some(path)
}

/// Leaves out what some system doesn't take in a file's name.
fn safe_name(name: &str) -> String {
    let clean: String = name
        .chars()
        .map(|c| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { '_' } else { c })
        .take(80)
        .collect();
    let clean = clean.trim().trim_start_matches('.');
    if clean.is_empty() { "sessao".into() } else { clean.to_owned() }
}

fn create(plan: &Plan, time: &str, kind: &str) -> std::io::Result<(std::fs::File, PathBuf)> {
    std::fs::create_dir_all(&plan.folder)?;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let base = format!("{}-{time}", safe_name(&plan.name));
    let mut n = 1;
    loop {
        // Two sessions with one name may start in the same second.
        let name = if n == 1 { format!("{base}.{kind}") } else { format!("{base}-{n}.{kind}") };
        let path = plan.folder.join(name);
        match options.open(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && n < 1000 => n += 1,
            done => return done.map(|f| (f, path)),
        }
    }
}

fn now() -> String {
    chrono::Local::now().format("%Y%m%d-%H%M%S").to_string()
}

/// Writes a terminal's text to a new file of its own: name-YYYYMMDD-HHMMSS.txt.
pub fn save(folder: &Path, name: &str, text: &str) -> std::io::Result<PathBuf> {
    let plan = Plan { folder: folder.to_owned(), name: name.to_owned() };
    let (mut file, path) = create(&plan, &now(), "txt")?;
    file.write_all(text.as_bytes())?;
    Ok(path)
}

/// An open file. Writing happens on a thread of its own: a slow disk never holds up a terminal.
pub struct Recorder {
    send: Option<mpsc::Sender<(Vec<u8>, usize)>>,
    writer: Option<std::thread::JoinHandle<()>>,
    pub path: PathBuf,
}

impl Recorder {
    /// `failed` hears why, once, if the file can't be written any more.
    pub fn start(plan: &Plan, failed: impl FnOnce(String) + Send + 'static) -> Result<Self, String> {
        let (mut file, path) = create(plan, &now(), "log").map_err(|e| describe(&plan.folder, &e))?;
        let (send, receive) = mpsc::channel::<(Vec<u8>, usize)>();
        let place = path.clone();
        let writer = std::thread::spawn(move || {
            let (mut parser, mut lines) = (Parser::new(), Lines::default());
            for (bytes, width) in receive {
                lines.width = width.max(1);
                parser.advance(&mut lines, &bytes);
                if lines.done.is_empty() {
                    continue;
                }
                if let Err(e) = file.write_all(lines.done.as_bytes()) {
                    return failed(describe(&place, &e));
                }
                lines.done.clear();
            }
            lines.finish();
            file.write_all(lines.done.as_bytes()).ok();
        });
        Ok(Self { send: Some(send), writer: Some(writer), path })
    }

    pub fn write(&self, bytes: &[u8], width: usize) {
        if let Some(send) = &self.send {
            send.send((bytes.to_vec(), width)).ok();
        }
    }
}

impl Drop for Recorder {
    /// Everything received so far is in the file when this returns.
    fn drop(&mut self) {
        self.send = None;
        if let Some(writer) = self.writer.take() {
            writer.join().ok();
        }
    }
}

fn describe(place: &Path, e: &std::io::Error) -> String {
    trf!(
        "Não foi possível gravar a saída da sessão em {}: {e}",
        "Could not write the session output to {}: {e}",
        place.display()
    )
}

/// Rebuilds lines from what a terminal receives. A line longer than the screen goes on below, but
/// is one line here: `at` counts from its start, across those rows.
struct Lines {
    line: Vec<char>,
    at: usize,
    width: usize,
    /// The last column was just filled: the cursor is still on that row.
    full: bool,
    other_screen: bool,
    done: String,
}

impl Default for Lines {
    fn default() -> Self {
        Self { line: Vec::new(), at: 0, width: 80, full: false, other_screen: false, done: String::new() }
    }
}

impl Lines {
    fn end_line(&mut self) {
        let text: String = self.line.drain(..).collect();
        self.done.push_str(text.trim_end());
        self.done.push('\n');
        (self.at, self.full) = (0, false);
    }

    fn finish(&mut self) {
        if self.line.iter().any(|c| !c.is_whitespace()) {
            self.end_line();
        }
    }

    fn row_start(&self) -> usize {
        // The screen may have changed its width in the middle of a line.
        let row = (self.at / self.width).saturating_sub(usize::from(self.full));
        row * self.width
    }

    fn go(&mut self, to: usize) {
        (self.at, self.full) = (to.min(MAX_LINE), false);
    }
}

impl Perform for Lines {
    fn print(&mut self, c: char) {
        if self.other_screen {
            return;
        }
        if self.at >= MAX_LINE {
            self.end_line();
        }
        if self.line.len() <= self.at {
            self.line.resize(self.at + 1, ' ');
        }
        self.line[self.at] = c;
        self.at += 1;
        self.full = self.at % self.width == 0;
    }

    fn execute(&mut self, byte: u8) {
        if self.other_screen {
            return;
        }
        match byte {
            b'\n' | 0x0b | 0x0c => self.end_line(),
            b'\r' => self.go(self.row_start()),
            0x08 => self.go(self.at.saturating_sub(1)),
            b'\t' => self.go((self.at / 8 + 1) * 8),
            _ => {}
        }
    }

    fn csi_dispatch(&mut self, params: &Params, marks: &[u8], _: bool, action: char) {
        let first = params.iter().next().and_then(|p| p.first()).copied().unwrap_or(0) as usize;
        if marks == b"?" && matches!(action, 'h' | 'l') {
            if params.iter().any(|p| matches!(p, [47 | 1047 | 1049])) {
                self.other_screen = action == 'h';
            }
            return;
        }
        if self.other_screen || !marks.is_empty() {
            return;
        }
        let n = first.max(1);
        let (at, row) = (self.at, self.row_start());
        match action {
            'C' => self.go(at + n),
            'D' => self.go(at.saturating_sub(n).max(row)),
            'G' | '`' => self.go(row + n - 1),
            // Within one long line. Lines already finished stay as they are.
            'A' if row >= n * self.width => self.go(at - n * self.width),
            'B' if at + n * self.width <= self.line.len() => self.go(at + n * self.width),
            // From here to the end of the line, or of the screen.
            'K' | 'J' if first == 0 => self.line.truncate(at),
            'K' if first == 1 => {
                let to = (at + 1).min(self.line.len());
                self.line[row.min(to)..to].fill(' ');
            }
            'K' => self.line.truncate(row),
            // The screen was cleared or the cursor sent elsewhere: another line begins.
            'J' | 'H' | 'f' => {
                self.finish();
                self.line.clear();
                self.go(0);
            }
            'P' => {
                let from = at.min(self.line.len());
                let to = (at + n).min(self.line.len());
                self.line.drain(from..to);
            }
            '@' if at < self.line.len() && self.line.len() + n <= MAX_LINE => {
                self.line.splice(at..at, std::iter::repeat_n(' ', n));
            }
            'X' => {
                let to = (at + n).min(self.line.len());
                self.line[at.min(to)..to].fill(' ');
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(input: &str, width: usize) -> String {
        let (mut parser, mut lines) = (Parser::new(), Lines { width, ..Default::default() });
        // In small pieces, as a network delivers them.
        for piece in input.as_bytes().chunks(3) {
            parser.advance(&mut lines, piece);
        }
        lines.finish();
        lines.done
    }

    #[test]
    fn lines_are_kept_as_they_looked() {
        assert_eq!(text("\x1b[1;32mana@web\x1b[0m:~$ ls\r\nação\r\n", 80), "ana@web:~$ ls\nação\n");
        assert_eq!(text("\x1b]0;título\x07$ lsx\x08 \x08\r\n", 80), "$ ls\n", "a corrected letter");
        assert_eq!(text("10%\r50%\r100%\r\n\r\nfim", 80), "100%\n\nfim\n", "a progress line");
        assert_eq!(text("$ abd\x08\x1b[1@c\r\n$ abc\x08\x08\x1b[1P\r\n", 80), "$ abcd\n$ ac\n", "letters put in and taken out");
        assert_eq!(text("a\tb\r\n", 80), "a       b\n");
        assert_eq!(text("velho\x1b[H\x1b[2Jnovo\r\n", 80), "velho\nnovo\n");
    }

    #[test]
    fn a_line_longer_than_the_screen_is_one_line() {
        // How shells go on to the next row: a space and a return.
        assert_eq!(text("$ echo 1 \r23\r\nok\r\n", 8), "$ echo 123\nok\n");
        assert_eq!(text("12345678\r\n9\r\n", 8), "12345678\n9\n");
        assert_eq!(text("12345678\rX\r\n", 8), "X2345678\n");
    }

    #[test]
    fn full_screen_programs_are_left_out() {
        assert_eq!(text("$ vim\r\n\x1b[?1049h\x1b[2;3Htexto\r\n~\x1b[?1049l$ fim\r\n", 80), "$ vim\n$ fim\n");
    }

    #[test]
    fn strange_movements_do_no_harm() {
        for a in "ABCDGHJKPX@`f".chars() {
            for n in ["", "0", "1", "2", "7", "65535"] {
                text(&format!("abc\x1b[{n}{a}d\x1b[{n}{a}\x1b[{n}{a}\r\x1b[{n}{a}xyz\x08\x08\x1b[{n}{a}"), 5);
            }
        }
    }

    #[test]
    fn files_have_the_session_and_the_time() {
        let folder = std::env::temp_dir().join(format!("mao-sshclient-log-{:x}", rand::random::<u64>()));
        let plan = Plan { folder: folder.join("novos"), name: "Loja: site/1".into() };
        let one = create(&plan, "20261224-130501", "log").unwrap().1;
        let two = create(&plan, "20261224-130501", "log").unwrap().1;
        assert_eq!(one.file_name().unwrap(), "Loja_ site_1-20261224-130501.log");
        assert_eq!(two.file_name().unwrap(), "Loja_ site_1-20261224-130501-2.log");
        assert_eq!(safe_name(" ../.."), "_..".to_owned());
        assert_eq!(safe_name("ana@10.0.0.1"), "ana@10.0.0.1");

        let r = Recorder::start(&plan, |e| panic!("{e}")).unwrap();
        let name = r.path.file_name().unwrap().to_str().unwrap().to_owned();
        let time = name.strip_prefix("Loja_ site_1-").unwrap().strip_suffix(".log").unwrap();
        assert!(time.len() == 15 && time.bytes().enumerate().all(|(i, b)| if i == 8 { b == b'-' } else { b.is_ascii_digit() }));
        r.write(b"ol", 80);
        r.write("á\r\nsem fim".as_bytes(), 80);
        let path = r.path.clone();
        drop(r);
        assert_eq!(std::fs::read_to_string(path).unwrap(), "olá\nsem fim\n");
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn terminals_with_one_name_are_saved_apart() {
        let folder = std::env::temp_dir().join(format!("mao-sshclient-save-{:x}", rand::random::<u64>()));
        let one = save(&folder, "Loja/1", "um\n").unwrap();
        let two = save(&folder, "Loja/1", "dois\n").unwrap();
        assert_ne!(one, two);
        assert_eq!(one.extension().unwrap(), "txt");
        assert_eq!(std::fs::read_to_string(one).unwrap(), "um\n");
        assert_eq!(std::fs::read_to_string(two).unwrap(), "dois\n");
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_folder_from_another_system_is_noticed() {
        assert_eq!(folder("  "), Some(usual_folder()));
        assert_eq!(folder("pasta"), None);
        assert_eq!(folder(if cfg!(windows) { "/home/ana/logs" } else { r"C:\logs" }), None);
        assert!(folder("~/logs").unwrap().is_absolute());
    }
}
