//! Full-screen terminal UI: the sandbox picker and the create form.

pub mod form;
pub mod select;

use std::fmt;

use anyhow::Result;
use ratatui::DefaultTerminal;
use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::widgets::{Block, Clear};

/// Returned as an error when the user presses Ctrl-C.
#[derive(Debug)]
pub struct Interrupted;

impl fmt::Display for Interrupted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Interrupted")
    }
}

impl std::error::Error for Interrupted {}

pub fn highlight() -> Style {
    Style::new().fg(Color::Black).bg(Color::Cyan)
}

pub fn dim() -> Style {
    Style::new().add_modifier(Modifier::DIM)
}

pub fn bold() -> Style {
    Style::new().add_modifier(Modifier::BOLD)
}

/// Run `f` with the terminal in full-screen raw mode, restoring it
/// afterwards (also on panic, via ratatui's hook).
pub fn with_terminal<T>(f: impl FnOnce(&mut DefaultTerminal) -> Result<T>) -> Result<T> {
    let mut terminal = ratatui::try_init()?;
    let result = f(&mut terminal);
    ratatui::restore();
    result
}

/// Wait for the next key press. Returns None for events that only need a
/// redraw (resize, etc.), and [`Interrupted`] for Ctrl-C.
pub fn next_key() -> Result<Option<KeyEvent>> {
    match event::read()? {
        Event::Key(key) if key.kind != KeyEventKind::Release => {
            if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
                return Err(Interrupted.into());
            }
            Ok(Some(key))
        }
        _ => Ok(None),
    }
}

pub fn text_len(s: &str) -> usize {
    s.chars().count()
}

/// Write `text` at (`x`, `y`) relative to `area`, clipped to leave the
/// right-hand column (the border) untouched.
pub fn put(buf: &mut Buffer, area: Rect, y: u16, x: u16, text: &str, style: Style) {
    if y >= area.height {
        return;
    }
    let width = area.width as i32 - x as i32 - 1;
    if width > 0 {
        buf.set_stringn(area.x + x, area.y + y, text, width as usize, style);
    }
}

fn centered(outer: usize, inner: usize) -> u16 {
    ((outer as i64 - inner as i64) / 2).max(1) as u16
}

/// Draw a border around the screen and a centered box big enough for
/// `inner_h` x `inner_w` of content, with `title` and `footer` on its
/// border. Returns the box area (including its border), or None if the
/// terminal is too small.
pub fn draw_frame(
    frame: &mut Frame,
    inner_h: usize,
    inner_w: usize,
    title: &str,
    footer: &str,
) -> Option<Rect> {
    let area = frame.area();
    let (h, w) = (area.height as usize, area.width as usize);
    let box_w = (inner_w + 2).min(w.saturating_sub(2));
    let box_h = (inner_h + 2).min(h.saturating_sub(2));
    frame.render_widget(Block::bordered(), area);
    if box_w < 4 || box_h < 3 {
        return None;
    }
    let rect = Rect::new(
        area.x + ((w - box_w) / 2) as u16,
        area.y + ((h - box_h) / 2) as u16,
        box_w as u16,
        box_h as u16,
    );
    frame.render_widget(Clear, rect);
    frame.render_widget(Block::bordered(), rect);
    let buf = frame.buffer_mut();
    put(
        buf,
        rect,
        0,
        centered(box_w, text_len(title)),
        title,
        bold(),
    );
    put(
        buf,
        rect,
        rect.height - 1,
        centered(box_w, text_len(footer)),
        footer,
        dim(),
    );
    Some(rect)
}

#[cfg(test)]
pub(crate) mod test_util {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    pub fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    pub fn ch(c: char) -> KeyEvent {
        key(KeyCode::Char(c))
    }

    pub fn ctrl(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
    }

    /// Render with `draw` on a `w`x`h` test terminal; returns the screen
    /// as lines of text.
    pub fn render(w: u16, h: u16, draw: impl FnOnce(&mut ratatui::Frame)) -> Vec<String> {
        let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
        terminal.draw(draw).unwrap();
        let buf = terminal.backend().buffer().clone();
        (0..h)
            .map(|y| (0..w).map(|x| buf[(x, y)].symbol().to_string()).collect())
            .collect()
    }
}
