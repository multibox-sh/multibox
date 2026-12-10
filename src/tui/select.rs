//! Menu for picking a sandbox to open (or starting a new one).

use std::collections::HashSet;

use anyhow::Result;
use ratatui::DefaultTerminal;
use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::style::Style;

use super::{dim, draw_frame, highlight, next_key, put, text_len};
use crate::config::Config;
use crate::openshell::Sandbox;
use crate::paths::Dirs;
use crate::project::Spec;

#[derive(Debug, PartialEq, Eq)]
pub enum MenuAction {
    Open(String),
    Create(Box<Spec>),
}

#[derive(Debug, PartialEq, Eq)]
enum KeyResult {
    Continue,
    Quit,
    New,
    Open(String),
}

const TITLE: &str = " OpenShell sandboxes ";
const FOOTER: &str = " ↑/↓ move · Enter open · n new · q quit ";
const EMPTY: &str = " No sandboxes yet - press n to create one ";

pub struct SelectMenu {
    sandboxes: Vec<Sandbox>,
    open_names: HashSet<String>,
    /// Indices of sandboxes that can be opened (Ready).
    selectable: Vec<usize>,
    current: Option<usize>,
    top: usize,
    name_w: usize,
    phase_w: usize,
    content_w: usize,
}

impl SelectMenu {
    pub fn new(sandboxes: Vec<Sandbox>, open_names: HashSet<String>) -> Self {
        let selectable: Vec<usize> = (0..sandboxes.len())
            .filter(|&i| sandboxes[i].is_ready())
            .collect();
        let width = |f: fn(&Sandbox) -> &str, min| {
            sandboxes
                .iter()
                .map(|s| text_len(f(s)))
                .max()
                .unwrap_or(0)
                .max(min)
        };
        let mut menu = SelectMenu {
            name_w: width(|s| &s.name, 4),
            phase_w: width(|s| &s.phase, 5),
            current: selectable.first().copied(),
            selectable,
            open_names,
            sandboxes,
            top: 0,
            content_w: 0,
        };
        menu.content_w = menu
            .sandboxes
            .iter()
            .map(|s| text_len(&menu.row_text(s)))
            .chain([TITLE, FOOTER, EMPTY].map(text_len))
            .max()
            .unwrap();
        menu
    }

    pub fn existing(&self) -> HashSet<String> {
        self.sandboxes.iter().map(|s| s.name.clone()).collect()
    }

    fn row_text(&self, s: &Sandbox) -> String {
        let mark = if self.open_names.contains(&s.name) {
            '●'
        } else {
            ' '
        };
        format!(
            " {mark} {:<nw$}  {:<pw$}  {} ",
            s.name,
            s.phase,
            s.created_at,
            nw = self.name_w,
            pw = self.phase_w
        )
    }

    fn handle_key(&mut self, key: KeyEvent) -> KeyResult {
        match key.code {
            KeyCode::Char('q') | KeyCode::Esc => return KeyResult::Quit,
            KeyCode::Char('n') => return KeyResult::New,
            _ => {}
        }
        let Some(current) = self.current else {
            return KeyResult::Continue;
        };
        let pos = self.selectable.iter().position(|&i| i == current).unwrap();
        let last = self.selectable.len() - 1;
        let new_pos = match key.code {
            KeyCode::Up | KeyCode::Char('k') => pos.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => (pos + 1).min(last),
            KeyCode::Home | KeyCode::Char('g') => 0,
            KeyCode::End | KeyCode::Char('G') => last,
            KeyCode::Enter => return KeyResult::Open(self.sandboxes[current].name.clone()),
            _ => pos,
        };
        self.current = Some(self.selectable[new_pos]);
        KeyResult::Continue
    }

    pub fn render(&mut self, frame: &mut Frame) {
        let h = frame.area().height as usize;
        let visible = self.sandboxes.len().max(1).min(h.saturating_sub(6)).max(1);
        if let Some(current) = self.current {
            if current < self.top {
                self.top = current;
            } else if current >= self.top + visible {
                self.top = current + 1 - visible;
            }
        }

        let Some(win) = draw_frame(frame, visible + 2, self.content_w, TITLE, FOOTER) else {
            return;
        };
        let buf = frame.buffer_mut();
        if self.sandboxes.is_empty() {
            put(buf, win, 2, 1, EMPTY, dim());
        }
        for (row, i) in (self.top..self.sandboxes.len()).take(visible).enumerate() {
            let style = if Some(i) == self.current {
                highlight()
            } else if !self.sandboxes[i].is_ready() {
                dim()
            } else {
                Style::new()
            };
            let text = format!(
                "{:<w$}",
                self.row_text(&self.sandboxes[i]),
                w = self.content_w
            );
            put(buf, win, row as u16 + 2, 1, &text, style);
        }
    }
}

/// Run the menu; returns what to do, or None if the user quit.
pub fn run(
    terminal: &mut DefaultTerminal,
    sandboxes: Vec<Sandbox>,
    open_names: HashSet<String>,
) -> Result<Option<MenuAction>> {
    let mut menu = SelectMenu::new(sandboxes, open_names);
    loop {
        terminal.draw(|f| menu.render(f))?;
        let Some(key) = next_key()? else { continue };
        match menu.handle_key(key) {
            KeyResult::Continue => {}
            KeyResult::Quit => return Ok(None),
            KeyResult::Open(name) => return Ok(Some(MenuAction::Open(name))),
            KeyResult::New => {
                let config = Config::load(&Dirs::from_env()?)?;
                let (repos, agents) = (config.repos(), crate::agent::usable(&config));
                if let Some(spec) =
                    super::form::run(terminal, Spec::default(), menu.existing(), repos, agents)?
                {
                    return Ok(Some(MenuAction::Create(Box::new(spec))));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::test_util::{ch, key, render};

    fn sb(name: &str, phase: &str) -> Sandbox {
        Sandbox {
            name: name.into(),
            phase: phase.into(),
            created_at: "2026-11-20T10:00:00Z".into(),
            ..Sandbox::default()
        }
    }

    fn menu() -> SelectMenu {
        SelectMenu::new(
            vec![
                sb("mcp-a", "Ready"),
                sb("mcp-b", "Provisioning"),
                sb("mcp-c", "Ready"),
            ],
            ["mcp-c".to_string()].into(),
        )
    }

    #[test]
    fn skips_unready() {
        let mut m = menu();
        assert_eq!(m.current, Some(0));
        m.handle_key(key(KeyCode::Down));
        assert_eq!(m.current, Some(2));
        m.handle_key(ch('j'));
        assert_eq!(m.current, Some(2));
        m.handle_key(ch('g'));
        assert_eq!(m.current, Some(0));
        m.handle_key(key(KeyCode::End));
        assert_eq!(
            m.handle_key(key(KeyCode::Enter)),
            KeyResult::Open("mcp-c".into())
        );
    }

    #[test]
    fn quit_and_new() {
        let mut m = SelectMenu::new(vec![sb("x", "Error")], HashSet::new());
        assert_eq!(m.current, None);
        assert_eq!(m.handle_key(key(KeyCode::Enter)), KeyResult::Continue);
        assert_eq!(m.handle_key(ch('n')), KeyResult::New);
        assert_eq!(m.handle_key(key(KeyCode::Esc)), KeyResult::Quit);
    }

    #[test]
    fn renders_rows() {
        let mut m = menu();
        let screen = render(80, 20, |f| m.render(f));
        let text = screen.join("\n");
        assert!(text.contains("OpenShell sandboxes"));
        assert!(text.contains("  mcp-a  Ready         2026-11-20T10:00:00Z"));
        assert!(text.contains("● mcp-c  Ready"));
    }

    #[test]
    fn renders_empty_and_scrolls() {
        let mut m = SelectMenu::new(vec![], HashSet::new());
        let text = render(80, 20, |f| m.render(f)).join("\n");
        assert!(text.contains("No sandboxes yet"));

        let many: Vec<_> = (0..30)
            .map(|i| sb(&format!("mcp-{i:02}"), "Ready"))
            .collect();
        let mut m = SelectMenu::new(many, HashSet::new());
        m.handle_key(key(KeyCode::End));
        let text = render(80, 20, |f| m.render(f)).join("\n");
        assert!(text.contains("mcp-29"));
        assert!(!text.contains("mcp-00"));
    }
}
