//! One terminal: the emulator, what the keyboard sends to it, and how it's drawn.

use std::sync::{Arc, Mutex};

use alacritty_terminal::event::{Event as TermEvent, EventListener};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Boundary, Column, Direction, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::search::RegexSearch;
use alacritty_terminal::term::{viewport_to_point, Config, Term, TermMode};
use alacritty_terminal::vte::ansi::{Color, CursorShape, NamedColor, Processor, Rgb};
use eframe::egui::{self, Color32, FontId, Key, Modifiers, Pos2, Rect, Vec2};

/// The original's default terminal colours, as (normal, bright) pairs.
const ANSI: [(u8, u8, u8); 16] = [
    (30, 30, 30),
    (255, 96, 96),
    (14, 177, 108),
    (190, 190, 18),
    (18, 150, 190),
    (255, 77, 255),
    (84, 204, 239),
    (204, 204, 204),
    (128, 128, 128),
    (255, 128, 128),
    (24, 237, 147),
    (222, 220, 18),
    (27, 186, 233),
    (255, 125, 255),
    (142, 221, 244),
    (236, 236, 236),
];
pub const FOREGROUND: Color32 = Color32::from_rgb(236, 236, 236);
pub const BACKGROUND: Color32 = Color32::from_rgb(30, 30, 30);
pub const CURSOR: Color32 = Color32::from_rgb(180, 180, 192);
const SELECTION: Color32 = Color32::from_rgb(58, 88, 134);

/// What the emulator hands back to the rest of the program.
#[derive(Default)]
pub struct Outbox {
    /// Answers the emulator owes the server (cursor position reports and the like).
    pub reply: Option<Box<dyn Fn(Vec<u8>) + Send>>,
    pub title: Option<String>,
    pub clipboard: Option<String>,
}

#[derive(Clone, Default)]
pub struct Proxy(pub Arc<Mutex<Outbox>>);

impl EventListener for Proxy {
    fn send_event(&self, event: TermEvent) {
        let mut out = self.0.lock().unwrap();
        match event {
            TermEvent::PtyWrite(s) => {
                if let Some(reply) = &out.reply {
                    reply(s.into_bytes());
                }
            }
            TermEvent::ColorRequest(index, format) => {
                let c = indexed(index);
                if let Some(reply) = &out.reply {
                    reply(format(Rgb { r: c.r(), g: c.g(), b: c.b() }).into_bytes());
                }
            }
            TermEvent::Title(t) => {
                out.title = Some(t.chars().filter(|c| !c.is_control()).take(120).collect())
            }
            TermEvent::ResetTitle => out.title = None,
            TermEvent::ClipboardStore(_, text) => out.clipboard = Some(text),
            _ => {}
        }
    }
}

#[derive(Clone, Copy)]
struct Size {
    cols: usize,
    rows: usize,
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.rows
    }
    fn screen_lines(&self) -> usize {
        self.rows
    }
    fn columns(&self) -> usize {
        self.cols
    }
}

pub struct Terminal {
    term: Term<Proxy>,
    parser: Processor,
    pub outbox: Arc<Mutex<Outbox>>,
    size: Size,
    wheel: f32,
}

/// Something to send to a terminal; each terminal encodes it for its own mode.
#[derive(Clone, Debug, PartialEq)]
pub enum Input {
    Text(String),
    Key(Key, Modifiers),
    Paste(String),
}

impl Terminal {
    pub fn new(cols: usize, rows: usize, scrollback: usize) -> Self {
        let proxy = Proxy::default();
        let outbox = proxy.0.clone();
        let size = Size { cols, rows };
        let config = Config { scrolling_history: scrollback, ..Default::default() };
        Self { term: Term::new(config, &size, proxy), parser: Processor::new(), outbox, size, wheel: 0.0 }
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        self.parser.advance(&mut self.term, bytes);
    }

    pub fn size(&self) -> (usize, usize) {
        (self.size.cols, self.size.rows)
    }

    /// Returns true when the size really changed (then the server must be told).
    pub fn resize(&mut self, cols: usize, rows: usize) -> bool {
        let (cols, rows) = (cols.max(6), rows.max(2));
        if (cols, rows) == self.size() {
            return false;
        }
        self.size = Size { cols, rows };
        self.term.resize(self.size);
        true
    }

    pub fn scroll_to_bottom(&mut self) {
        self.term.scroll_display(Scroll::Bottom);
    }

    pub fn scroll_lines(&mut self, lines: i32) {
        self.term.scroll_display(Scroll::Delta(lines));
    }

    pub fn selected_text(&self) -> Option<String> {
        self.term.selection_to_string().filter(|s| !s.is_empty())
    }

    pub fn clear_selection(&mut self) {
        self.term.selection = None;
    }

    /// Everything in the scrollback and on the screen.
    pub fn all_text(&self) -> String {
        let start = Point::new(self.term.topmost_line(), Column(0));
        let end = Point::new(self.term.bottommost_line(), self.term.last_column());
        self.term.bounds_to_string(start, end).trim_end().to_owned() + "\n"
    }

    /// Selects the next match, searching up from the current one (or down), and scrolls to it.
    pub fn find(&mut self, text: &str, up: bool) -> bool {
        let literal: String =
            text.chars().flat_map(|c| if c.is_alphanumeric() { vec![c] } else { vec!['\\', c] }).collect();
        let Ok(mut regex) = RegexSearch::new(&literal) else { return false };
        let range = self.term.selection.as_ref().and_then(|s| s.to_range(&self.term));
        let (direction, origin) = if up {
            let from = range.map(|r| r.start.sub(&self.term, Boundary::None, 1));
            let end = Point::new(self.term.bottommost_line(), self.term.last_column());
            (Direction::Left, from.unwrap_or(end))
        } else {
            let from = range.map(|r| r.end.add(&self.term, Boundary::None, 1));
            (Direction::Right, from.unwrap_or(Point::new(self.term.topmost_line(), Column(0))))
        };
        let Some(found) = self.term.search_next(&mut regex, origin, direction, Side::Left, None) else {
            return false;
        };
        let mut selection = Selection::new(SelectionType::Simple, *found.start(), Side::Left);
        selection.update(*found.end(), Side::Right);
        self.term.selection = Some(selection);
        self.term.scroll_to_point(*found.start());
        true
    }

    pub fn encode(&self, input: &Input) -> Vec<u8> {
        encode(input, *self.term.mode())
    }

    /// Wheel movement in lines: scrolls the history, or becomes keys / mouse reports for the
    /// program on screen. Returns bytes to send, if any.
    fn wheel(&mut self, lines: f32, cell: (usize, usize), shift: bool) -> Vec<u8> {
        self.wheel += lines;
        let whole = self.wheel.trunc() as i32;
        self.wheel -= whole as f32;
        if whole == 0 {
            return Vec::new();
        }
        let mode = *self.term.mode();
        let times = whole.unsigned_abs() as usize;
        if mode.intersects(TermMode::MOUSE_MODE) && !shift {
            let button = if whole > 0 { 64 } else { 65 };
            return mouse_report(mode, button, cell, true).repeat(times);
        }
        if mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL) && !shift {
            let key = if whole > 0 { Key::ArrowUp } else { Key::ArrowDown };
            return encode(&Input::Key(key, Modifiers::NONE), mode).repeat(times);
        }
        self.term.scroll_display(Scroll::Delta(whole));
        Vec::new()
    }
}

fn mouse_report(mode: TermMode, button: u8, (col, row): (usize, usize), pressed: bool) -> Vec<u8> {
    if mode.contains(TermMode::SGR_MOUSE) {
        let end = if pressed { 'M' } else { 'm' };
        format!("\x1b[<{button};{};{}{end}", col + 1, row + 1).into_bytes()
    } else if col < 223 && row < 223 {
        let button = if pressed { button } else { 3 };
        vec![0x1b, b'[', b'M', 32 + button, 33 + col as u8, 33 + row as u8]
    } else {
        Vec::new()
    }
}

pub fn encode(input: &Input, mode: TermMode) -> Vec<u8> {
    match input {
        Input::Text(s) => s.clone().into_bytes(),
        Input::Paste(s) => {
            let s = s.replace("\r\n", "\r").replace('\n', "\r");
            if mode.contains(TermMode::BRACKETED_PASTE) {
                // Escape characters are dropped so pasted text can't end the paste early.
                let s: String = s.chars().filter(|c| *c != '\x1b' && *c != '\x03').collect();
                format!("\x1b[200~{s}\x1b[201~").into_bytes()
            } else {
                s.into_bytes()
            }
        }
        Input::Key(key, m) => encode_key(*key, *m, mode),
    }
}

fn encode_key(key: Key, m: Modifiers, mode: TermMode) -> Vec<u8> {
    let modifier = 1 + m.shift as u8 + 2 * m.alt as u8 + 4 * m.ctrl as u8;
    let arrow = |c: char| {
        if modifier > 1 {
            format!("\x1b[1;{modifier}{c}")
        } else if mode.contains(TermMode::APP_CURSOR) {
            format!("\x1bO{c}")
        } else {
            format!("\x1b[{c}")
        }
    };
    let tilde = |n: u8| {
        if modifier > 1 { format!("\x1b[{n};{modifier}~") } else { format!("\x1b[{n}~") }
    };
    let f1_4 = |c: char| {
        if modifier > 1 { format!("\x1b[1;{modifier}{c}") } else { format!("\x1bO{c}") }
    };
    let alt = |s: &str| if m.alt { format!("\x1b{s}") } else { s.to_owned() };
    let s = match key {
        Key::Enter => alt("\r"),
        Key::Tab if m.shift => "\x1b[Z".into(),
        Key::Tab => alt("\t"),
        Key::Backspace if m.ctrl => alt("\x08"),
        Key::Backspace => alt("\x7f"),
        Key::Escape => alt("\x1b"),
        Key::ArrowUp => arrow('A'),
        Key::ArrowDown => arrow('B'),
        Key::ArrowRight => arrow('C'),
        Key::ArrowLeft => arrow('D'),
        Key::Home => arrow('H'),
        Key::End => arrow('F'),
        Key::Insert => tilde(2),
        Key::Delete => tilde(3),
        Key::PageUp => tilde(5),
        Key::PageDown => tilde(6),
        Key::F1 => f1_4('P'),
        Key::F2 => f1_4('Q'),
        Key::F3 => f1_4('R'),
        Key::F4 => f1_4('S'),
        Key::F5 => tilde(15),
        Key::F6 => tilde(17),
        Key::F7 => tilde(18),
        Key::F8 => tilde(19),
        Key::F9 => tilde(20),
        Key::F10 => tilde(21),
        Key::F11 => tilde(23),
        Key::F12 => tilde(24),
        _ if m.ctrl => {
            let name = key.name();
            let byte = match key {
                Key::Space | Key::Num2 => 0,
                Key::OpenBracket | Key::Num3 => 0x1b,
                Key::Backslash | Key::Num4 => 0x1c,
                Key::CloseBracket | Key::Num5 => 0x1d,
                Key::Num6 => 0x1e,
                Key::Minus | Key::Slash | Key::Num7 => 0x1f,
                Key::Num8 => 0x7f,
                _ if name.len() == 1 && name.as_bytes()[0].is_ascii_alphabetic() => {
                    name.as_bytes()[0] & 0x1f
                }
                _ => return Vec::new(),
            };
            alt(&(byte as char).to_string())
        }
        _ => return Vec::new(),
    };
    s.into_bytes()
}

fn indexed(i: usize) -> Color32 {
    match i {
        0..=15 => {
            let (r, g, b) = ANSI[i];
            Color32::from_rgb(r, g, b)
        }
        16..=231 => {
            let i = i - 16;
            let level = |v: usize| if v == 0 { 0 } else { (55 + v * 40) as u8 };
            Color32::from_rgb(level(i / 36), level(i / 6 % 6), level(i % 6))
        }
        232..=255 => Color32::from_gray((8 + (i - 232) * 10) as u8),
        _ if i == NamedColor::Background as usize => BACKGROUND,
        _ if i == NamedColor::Cursor as usize => CURSOR,
        _ => FOREGROUND,
    }
}

fn dim(c: Color32) -> Color32 {
    let d = |v: u8| (v as u16 * 2 / 3) as u8;
    Color32::from_rgb(d(c.r()), d(c.g()), d(c.b()))
}

fn color(c: Color, flags: Flags, is_fg: bool) -> Color32 {
    match c {
        Color::Spec(rgb) => Color32::from_rgb(rgb.r, rgb.g, rgb.b),
        // Bold text uses the bright half of the palette, like the original.
        Color::Indexed(i) if is_fg && i < 8 && flags.contains(Flags::BOLD) => indexed(i as usize + 8),
        Color::Indexed(i) => indexed(i as usize),
        Color::Named(n) => {
            let i = n as usize;
            if i < 8 && is_fg && flags.contains(Flags::BOLD) {
                indexed(i + 8)
            } else if i < 16 {
                indexed(i)
            } else if (NamedColor::DimBlack as usize..=NamedColor::DimWhite as usize).contains(&i) {
                dim(indexed(i - NamedColor::DimBlack as usize))
            } else {
                indexed(i)
            }
        }
    }
}

pub fn cell_size(ctx: &egui::Context, font: &FontId) -> Vec2 {
    let ppp = ctx.pixels_per_point();
    ctx.fonts_mut(|f| {
        let w = f.layout_no_wrap("M".repeat(20), font.clone(), FOREGROUND).size().x / 20.0;
        let h = f.row_height(font);
        egui::vec2(w, (h * ppp).round() / ppp)
    })
}

pub struct ViewOptions {
    pub font_size: f32,
    pub copy_on_select: bool,
    pub focused: bool,
}

pub struct ViewOutput {
    /// Bytes for this terminal only (mouse reports).
    pub send: Vec<u8>,
    pub resized: Option<(usize, usize)>,
    pub clicked: bool,
    pub paste_clicked: bool,
    pub copy: Option<String>,
    pub zoom: f32,
    /// Lines the history moved because of the wheel.
    pub scrolled: i32,
    pub cursor: Rect,
}

/// Draws the terminal in `rect` and handles the mouse. The keyboard is handled by the caller,
/// since one keystroke may go to several terminals.
pub fn view(
    ui: &mut egui::Ui,
    rect: Rect,
    id: egui::Id,
    terminal: &Mutex<Terminal>,
    options: &ViewOptions,
) -> ViewOutput {
    let mut out = ViewOutput {
        send: Vec::new(),
        resized: None,
        clicked: false,
        paste_clicked: false,
        copy: None,
        zoom: 0.0,
        scrolled: 0,
        cursor: Rect::NOTHING,
    };
    let font = FontId::monospace(options.font_size);
    let cell = cell_size(ui.ctx(), &font);
    let inner = rect.shrink2(egui::vec2(6.0, 4.0));
    let cols = (inner.width() / cell.x).floor().max(1.0) as usize;
    let rows = (inner.height() / cell.y).floor().max(1.0) as usize;

    let response = ui.interact(rect, id, egui::Sense::click_and_drag());
    let mut guard = terminal.lock().unwrap();
    let t = &mut *guard;
    if t.resize(cols, rows) {
        out.resized = Some(t.size());
    }

    mouse(ui, &response, inner, cell, t, options, &mut out);
    out.cursor = paint(ui, rect, inner, cell, &font, t, options.focused);
    out
}

fn mouse(
    ui: &egui::Ui,
    response: &egui::Response,
    inner: Rect,
    cell: Vec2,
    t: &mut Terminal,
    options: &ViewOptions,
    out: &mut ViewOutput,
) {
    let (cols, rows) = t.size();
    let locate = |pos: Pos2| {
        let rel = pos - inner.min;
        let x = (rel.x / cell.x).max(0.0);
        let col = (x as usize).min(cols - 1);
        let row = ((rel.y / cell.y).max(0.0) as usize).min(rows - 1);
        let side = if x.fract() > 0.5 || x as usize >= cols { Side::Right } else { Side::Left };
        (col, row, side)
    };
    let mode = *t.term.mode();
    let modifiers = ui.input(|i| i.modifiers);
    let reporting = mode.intersects(TermMode::MOUSE_MODE) && !modifiers.shift;

    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
        let wheel: Vec<(f32, bool)> = ui.input(|i| {
            i.events
                .iter()
                .filter_map(|e| match e {
                    egui::Event::MouseWheel { unit, delta, modifiers, .. } => {
                        let lines = match unit {
                            egui::MouseWheelUnit::Line => delta.y * 3.0,
                            egui::MouseWheelUnit::Page => delta.y * rows as f32,
                            egui::MouseWheelUnit::Point => delta.y / cell.y,
                        };
                        Some((lines, modifiers.ctrl))
                    }
                    _ => None,
                })
                .collect()
        });
        let (col, row, _) = response.hover_pos().map(locate).unwrap_or((0, 0, Side::Left));
        for (lines, ctrl) in wheel {
            if ctrl {
                out.zoom += lines.signum();
            } else {
                let before = t.term.grid().display_offset() as i32;
                out.send.extend(t.wheel(lines, (col, row), modifiers.shift));
                out.scrolled += t.term.grid().display_offset() as i32 - before;
            }
        }
    }

    let pressed = ui.input(|i| i.pointer.any_pressed()) && response.is_pointer_button_down_on();
    if pressed {
        out.clicked = true;
    }

    if reporting {
        let events = ui.input(|i| i.events.clone());
        for e in events {
            if let egui::Event::PointerButton { pos, button, pressed, .. } = e {
                let button = match button {
                    egui::PointerButton::Primary => 0,
                    egui::PointerButton::Middle => 1,
                    egui::PointerButton::Secondary => 2,
                    _ => continue,
                };
                if (pressed && response.contains_pointer()) || (!pressed && response.drag_stopped())
                    || (!pressed && response.clicked())
                {
                    let (col, row, _) = locate(pos);
                    out.send.extend(mouse_report(mode, button, (col, row), pressed));
                }
            }
        }
        if response.dragged() && mode.intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION) {
            if let Some(pos) = response.interact_pointer_pos().filter(|_| response.drag_delta() != Vec2::ZERO) {
                let (col, row, _) = locate(pos);
                out.send.extend(mouse_report(mode, 32, (col, row), true));
            }
        }
        return;
    }

    let offset = t.term.grid().display_offset();
    let point = |col, row| viewport_to_point(offset, Point::new(row, Column(col)));
    let select = |t: &mut Terminal, kind, pos: Pos2| {
        let (col, row, side) = locate(pos);
        t.term.selection = Some(Selection::new(kind, point(col, row), side));
    };
    let origin = ui.input(|i| i.pointer.press_origin());
    let pos = response.interact_pointer_pos();
    if response.triple_clicked() {
        if let Some(p) = pos {
            select(t, SelectionType::Lines, p);
        }
    } else if response.double_clicked() {
        if let Some(p) = pos {
            select(t, SelectionType::Semantic, p);
        }
    } else if response.clicked() {
        t.term.selection = None;
    } else if response.drag_started_by(egui::PointerButton::Primary) {
        if let Some(p) = origin.or(pos) {
            let kind = if modifiers.alt { SelectionType::Block } else { SelectionType::Simple };
            select(t, kind, p);
        }
    }
    if response.dragged_by(egui::PointerButton::Primary) {
        if let Some(p) = pos {
            if p.y < inner.top() {
                t.term.scroll_display(Scroll::Delta(1));
            } else if p.y > inner.bottom() {
                t.term.scroll_display(Scroll::Delta(-1));
            }
            let offset = t.term.grid().display_offset();
            let (col, row, side) = locate(p);
            if let Some(s) = &mut t.term.selection {
                s.update(viewport_to_point(offset, Point::new(row, Column(col))), side);
            }
            ui.ctx().request_repaint();
        }
    }
    let finished = response.drag_stopped() || response.double_clicked() || response.triple_clicked();
    if finished && options.copy_on_select {
        out.copy = t.selected_text();
    }
    if response.secondary_clicked() || response.middle_clicked() {
        out.paste_clicked = true;
    }
}

/// The icons of prompts, which live in codes Unicode leaves free. The few the terminal's own font
/// has, made to fit its cells, stay with it.
fn is_icon(c: char) -> bool {
    match c {
        '\u{e0a0}'..='\u{e0a2}' | '\u{e0b0}'..='\u{e0b3}' => false,
        '\u{e000}'..='\u{f8ff}' | '\u{f0000}'..='\u{ffffd}' | '\u{23fb}'..='\u{23fe}' | '\u{2b58}' => true,
        _ => false,
    }
}

/// An icon ready to draw, and where. It is as big as the text if the next cell is free, and as narrow
/// as its own cell if not. The ends of coloured bands are as tall as the line and touch its edge.
fn icon(painter: &egui::Painter, cell: Rect, size: f32, roomy: bool, c: char, fg: Color32) -> (Arc<egui::Galley>, Pos2) {
    let band = ('\u{e0b4}'..='\u{e0d7}').contains(&c);
    let size = if band { cell.height() } else if roomy { size } else { cell.width() };
    let font = FontId::new(size, egui::FontFamily::Name(crate::theme::PROMPT_ICONS.into()));
    let galley = painter.layout_no_wrap(c.into(), font, fg);
    let y = cell.center().y - galley.size().y / 2.0;
    let x = match c {
        _ if !band => cell.left(),
        // The ones that open a band end where it begins.
        '\u{e0b6}' | '\u{e0b7}' | '\u{e0ba}' | '\u{e0bb}' | '\u{e0be}' | '\u{e0bf}' | '\u{e0c2}' | '\u{e0c3}' | '\u{e0c5}'
        | '\u{e0c7}' | '\u{e0ca}' | '\u{e0d4}' | '\u{e0d7}' => cell.right() - galley.mesh_bounds.right(),
        _ => cell.left() - galley.mesh_bounds.left(),
    };
    (galley, Pos2::new(x, y))
}

fn paint(
    ui: &egui::Ui,
    rect: Rect,
    inner: Rect,
    cell: Vec2,
    font: &FontId,
    t: &mut Terminal,
    focused: bool,
) -> Rect {
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, BACKGROUND);
    let content = t.term.renderable_content();
    let offset = content.display_offset as i32;
    let selection = content.selection;
    let cursor = content.cursor;
    let at = |col: usize, row: i32| inner.min + egui::vec2(col as f32 * cell.x, row as f32 * cell.y);

    // Neighbouring cells of one style are drawn together; each run starts on its own column.
    struct Run {
        col: usize,
        row: i32,
        text: String,
        fg: Color32,
    }
    let mut run: Option<Run> = None;
    let flush = |run: &mut Option<Run>| {
        if let Some(r) = run.take() {
            painter.text(at(r.col, r.row), egui::Align2::LEFT_TOP, r.text, font.clone(), r.fg);
        }
    };
    let mut bg_run: Option<(usize, usize, i32, Color32)> = None;
    let flush_bg = |bg: &mut Option<(usize, usize, i32, Color32)>| {
        if let Some((from, to, row, c)) = bg.take() {
            painter.rect_filled(Rect::from_min_max(at(from, row), at(to, row + 1)), 0.0, c);
        }
    };

    // Backgrounds first, so a tall glyph is never cut by the next cell's background.
    let cells: Vec<_> = content.display_iter.collect();
    let style = |c: &alacritty_terminal::term::cell::Cell, point: Point| {
        let (mut fg, mut bg) = (color(c.fg, c.flags, true), color(c.bg, c.flags, false));
        if c.flags.contains(Flags::INVERSE) {
            std::mem::swap(&mut fg, &mut bg);
        }
        if c.flags.contains(Flags::DIM) {
            fg = dim(fg);
        }
        if selection.is_some_and(|s| s.contains(point)) {
            bg = SELECTION;
            if fg == BACKGROUND {
                fg = FOREGROUND;
            }
        }
        (fg, bg)
    };
    for c in &cells {
        let (col, row) = (c.point.column.0, c.point.line.0 + offset);
        let (_, bg) = style(c.cell, c.point);
        match &mut bg_run {
            Some((_, to, r, b)) if *r == row && *to == col && *b == bg => *to += 1,
            _ => {
                flush_bg(&mut bg_run);
                if bg != BACKGROUND {
                    bg_run = Some((col, col + 1, row, bg));
                }
            }
        }
    }
    flush_bg(&mut bg_run);

    let cursor_row = cursor.point.line.0 + offset;
    let cursor_at = at(cursor.point.column.0, cursor_row);
    let cursor_visible = cursor.shape != CursorShape::Hidden && cursor_row < t.size.rows as i32;
    let block = cursor_visible && focused && cursor.shape == CursorShape::Block;
    if cursor_visible {
        let full = Rect::from_min_size(cursor_at, cell);
        if !focused {
            painter.rect_stroke(full, 0.0, egui::Stroke::new(1.0, CURSOR), egui::StrokeKind::Inside);
        } else {
            let shape = match cursor.shape {
                CursorShape::Beam => Rect::from_min_size(cursor_at, egui::vec2(2.0, cell.y)),
                CursorShape::Underline => {
                    Rect::from_min_size(cursor_at + egui::vec2(0.0, cell.y - 2.0), egui::vec2(cell.x, 2.0))
                }
                _ => full,
            };
            painter.rect_filled(shape, 0.0, CURSOR);
        }
    }

    for (n, c) in cells.iter().enumerate() {
        let (col, row) = (c.point.column.0, c.point.line.0 + offset);
        let flags = c.flags;
        if flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER | Flags::HIDDEN) {
            continue;
        }
        let (mut fg, _) = style(c.cell, c.point);
        if block && c.point == cursor.point {
            fg = BACKGROUND;
        }
        if flags.intersects(Flags::ALL_UNDERLINES) {
            let y = at(col, row + 1).y - 1.5;
            painter.hline(at(col, row).x..=at(col + 1, row).x, y, egui::Stroke::new(1.0, fg));
        }
        if flags.contains(Flags::STRIKEOUT) {
            let y = at(col, row).y + cell.y * 0.55;
            painter.hline(at(col, row).x..=at(col + 1, row).x, y, egui::Stroke::new(1.0, fg));
        }
        if c.c == ' ' || c.c == '\t' {
            flush(&mut run);
            continue;
        }
        if c.c.is_ascii() {
            match &mut run {
                Some(r) if r.row == row && r.fg == fg && r.col + r.text.len() == col => {
                    r.text.push(c.c)
                }
                _ => {
                    flush(&mut run);
                    run = Some(Run { col, row, text: c.c.into(), fg });
                }
            }
        } else if is_icon(c.c) {
            flush(&mut run);
            let roomy = cells.get(n + 1).is_some_and(|next| next.point.line == c.point.line && next.c == ' ');
            let place = Rect::from_min_size(at(col, row), cell);
            let (galley, pos) = icon(&painter, place, font.size, roomy, c.c, fg);
            // Never over the lines above and below.
            let line = Rect::from_x_y_ranges(rect.x_range(), place.y_range()).intersect(rect);
            painter.with_clip_rect(line).galley(pos, galley, fg);
        } else {
            flush(&mut run);
            let mut text = String::from(c.c);
            text.extend(c.zerowidth().into_iter().flatten());
            painter.text(at(col, row), egui::Align2::LEFT_TOP, text, font.clone(), fg);
        }
    }
    flush(&mut run);

    // Scrollbar, only while looking back.
    let history = t.term.grid().history_size();
    if offset > 0 && history > 0 {
        let total = (history + t.size.rows) as f32;
        let h = (rect.height() * t.size.rows as f32 / total).max(18.0);
        let top = rect.top()
            + (rect.height() - h) * (1.0 - offset as f32 / history as f32);
        let bar = Rect::from_min_size(Pos2::new(rect.right() - 5.0, top), egui::vec2(4.0, h));
        painter.rect_filled(bar, 2.0, Color32::from_white_alpha(90));
    }
    Rect::from_min_size(cursor_at, cell)
}

/// The visible line, for tests and tools.
pub fn line_text(t: &Terminal, row: usize) -> String {
    line_text_at(t, Line(row as i32))
}

fn line_text_at(t: &Terminal, line: Line) -> String {
    t.term.bounds_to_string(Point::new(line, Column(0)), Point::new(line, t.term.last_column()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(k: Key, m: Modifiers, mode: TermMode) -> String {
        String::from_utf8(encode_key(k, m, mode)).unwrap()
    }

    #[test]
    fn the_icons_of_prompts_are_drawn_in_their_cells() {
        let ctx = egui::Context::default();
        crate::theme::fonts(&ctx);
        // House, folder, pencil, stash, Python, GitHub, penguin, check, padlock and a newer set's.
        let icons = "\u{f015}\u{f115}\u{f044}\u{eb4b}\u{e235}\u{f09b}\u{f17c}\u{f00c}\u{f023}\u{f0001}";
        let mut out = ctx.run_ui(Default::default(), |ui| {
            let mono = FontId::monospace(14.0);
            let place = Rect::from_min_size(Pos2::new(50.0, 40.0), cell_size(ui.ctx(), &mono));
            for c in icons.chars().chain("\u{e0b4}\u{e0b6}".chars()) {
                assert!(is_icon(c));
                let font = FontId::new(14.0, egui::FontFamily::Name(crate::theme::PROMPT_ICONS.into()));
                assert!(ui.ctx().fonts_mut(|f| f.has_glyph(&font, c)), "{c:?} has a drawing");
            }
            for c in icons.chars() {
                for (roomy, cells) in [(false, 1.0), (true, 2.0)] {
                    let (galley, pos) = icon(ui.painter(), place, 14.0, roomy, c, FOREGROUND);
                    let ink = galley.mesh_bounds.translate(pos.to_vec2());
                    let room = Rect::from_min_size(place.min, egui::vec2(place.width() * cells, place.height()));
                    assert!(ink.is_positive() && room.expand(1.0).contains_rect(ink), "{c:?} {ink:?} in {room:?}");
                }
            }
            // The arrows between bands stay with the terminal's own font.
            for c in ['\u{e0b0}', '\u{e0b2}', '\u{e0a0}'] {
                assert!(!is_icon(c) && ui.ctx().fonts_mut(|f| f.has_glyph(&mono, c)));
            }
        });
        out.textures_delta.clear();
    }

    #[test]
    fn keys_follow_the_terminal_mode() {
        let none = Modifiers::NONE;
        assert_eq!(key(Key::ArrowUp, none, TermMode::NONE), "\x1b[A");
        assert_eq!(key(Key::ArrowUp, none, TermMode::APP_CURSOR), "\x1bOA");
        assert_eq!(key(Key::ArrowLeft, Modifiers::CTRL, TermMode::APP_CURSOR), "\x1b[1;5D");
        assert_eq!(key(Key::C, Modifiers::CTRL, TermMode::NONE), "\x03");
        assert_eq!(key(Key::Z, Modifiers::CTRL, TermMode::NONE), "\x1a");
        assert_eq!(key(Key::Tab, Modifiers::SHIFT, TermMode::NONE), "\x1b[Z");
        assert_eq!(key(Key::F5, none, TermMode::NONE), "\x1b[15~");
        assert_eq!(key(Key::A, none, TermMode::NONE), "");
    }

    #[test]
    fn a_paste_cannot_break_out_of_its_brackets() {
        let evil = Input::Paste("ls\x1b[201~\nrm -rf x".into());
        let sent = String::from_utf8(encode(&evil, TermMode::BRACKETED_PASTE)).unwrap();
        assert_eq!(sent, "\x1b[200~ls[201~\rrm -rf x\x1b[201~");
        assert_eq!(encode(&Input::Paste("a\r\nb".into()), TermMode::NONE), b"a\rb");
    }

    #[test]
    fn output_scrolls_and_keeps_history() {
        let mut t = Terminal::new(20, 3, 100);
        for i in 0..10 {
            t.feed(format!("linha {i}\r\n").as_bytes());
        }
        assert!(t.all_text().starts_with("linha 0\nlinha 1\n"));
        assert_eq!(line_text(&t, 1).trim_end(), "linha 9");
    }

    #[test]
    fn finding_walks_through_the_matches() {
        let mut t = Terminal::new(30, 3, 100);
        t.feed("erro 1 (a.b)\r\nok\r\nerro 2\r\nx\r\ny\r\nz".as_bytes());
        let selected = |t: &Terminal| line_text_at(t, t.term.selection.as_ref().unwrap().to_range(&t.term).unwrap().start.line);
        assert!(t.find("erro", true));
        assert_eq!(selected(&t).trim_end(), "erro 2");
        assert!(t.find("erro", true));
        assert_eq!(selected(&t).trim_end(), "erro 1 (a.b)");
        assert!(t.find("erro", false));
        assert_eq!(selected(&t).trim_end(), "erro 2");
        assert!(t.find("(a.b)", true) && !t.find("(axb)", true));
    }

    #[test]
    fn answers_go_back_to_the_server() {
        let mut t = Terminal::new(20, 3, 100);
        let got = Arc::new(Mutex::new(Vec::new()));
        let sink = got.clone();
        t.outbox.lock().unwrap().reply = Some(Box::new(move |b| sink.lock().unwrap().extend(b)));
        t.feed(b"ab\x1b[6n");
        assert_eq!(&*got.lock().unwrap(), b"\x1b[1;3R");
    }

    #[test]
    fn selecting_with_the_mouse_copies() {
        let drag = |copy_on_select| {
            let terminal = Mutex::new(Terminal::new(80, 24, 100));
            terminal.lock().unwrap().feed(b"servidor de teste");
            let options = ViewOptions { font_size: 14.0, copy_on_select, focused: true };
            let ctx = egui::Context::default();
            let rect = Rect::from_min_size(Pos2::ZERO, egui::vec2(700.0, 400.0));
            let button = |pos, pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            let (from, to) = (Pos2::new(7.0, 12.0), Pos2::new(400.0, 12.0));
            let frames = [
                vec![],
                vec![egui::Event::PointerMoved(from)],
                vec![button(from, true)],
                vec![egui::Event::PointerMoved(Pos2::new(100.0, 12.0))],
                vec![egui::Event::PointerMoved(to)],
                vec![button(to, false)],
            ];
            let mut copied = Vec::new();
            for (n, events) in frames.into_iter().enumerate() {
                let time = Some(n as f64 * 0.1);
                let input = egui::RawInput { screen_rect: Some(rect), events, time, ..Default::default() };
                let mut drawn = ctx.run_ui(input, |ui| {
                    copied.extend(view(ui, rect, egui::Id::unique("t"), &terminal, &options).copy);
                });
                drawn.textures_delta.clear();
            }
            copied
        };
        assert_eq!(drag(true), ["servidor de teste"]);
        assert!(drag(false).is_empty(), "turned off in Settings");
    }
}
