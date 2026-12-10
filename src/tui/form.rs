//! Form for entering the details of a new sandbox.

use std::collections::HashSet;
use std::io::Write;

use anyhow::Result;
use ratatui::DefaultTerminal;
use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Position;
use ratatui::style::Style;

use super::{bold, dim, draw_frame, highlight, next_key, put, text_len};
use crate::agent::Agent;
use crate::project::{MAX_NAME_LEN, Repo, Spec};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Field {
    Project,
    Task,
    Agent,
    Create,
    Cancel,
}

const FIELDS: [Field; 5] = [
    Field::Project,
    Field::Task,
    Field::Agent,
    Field::Create,
    Field::Cancel,
];

impl Field {
    fn step(self, step: isize) -> Field {
        let i = FIELDS.iter().position(|&f| f == self).unwrap() as isize;
        FIELDS[(i + step).rem_euclid(FIELDS.len() as isize) as usize]
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum FormResult {
    Continue,
    Beep,
    Cancel,
    Create(Box<Spec>),
}

const TITLE: &str = " New sandbox ";
const FOOTER: &str = " Tab/↑/↓ move · ←/→ change · Enter create · Esc cancel ";
const LABEL_W: usize = 10;
/// How the form shows the choice of no agent.
const NO_AGENT: &str = "(none: a shell)";

pub struct CreateForm {
    spec: Spec,
    focus: Field,
    error: String,
    existing: HashSet<String>,
    repos: Vec<Repo>,
    agents: Vec<Agent>,
}

impl CreateForm {
    pub fn new(
        mut spec: Spec,
        existing: HashSet<String>,
        repos: Vec<Repo>,
        agents: Vec<Agent>,
    ) -> Self {
        if spec.repo.is_none()
            && let Some(first) = repos.first()
        {
            spec.project = first.name.clone();
            spec.repo = Some(first.clone());
        }
        if !spec.no_agent && spec.agent.is_none() {
            match agents.first() {
                Some(first) => {
                    spec.agent_name = first.name.clone();
                    spec.agent = Some(first.clone());
                }
                None => spec.no_agent = true,
            }
        }
        spec.slug.truncate(spec.max_slug());
        CreateForm {
            spec,
            focus: Field::Task,
            error: String::new(),
            existing,
            repos,
            agents,
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> FormResult {
        self.error.clear();
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc => return FormResult::Cancel,
            KeyCode::Tab | KeyCode::Down => self.focus = self.focus.step(1),
            KeyCode::BackTab | KeyCode::Up => self.focus = self.focus.step(-1),
            KeyCode::Enter => {
                if self.focus == Field::Cancel {
                    return FormResult::Cancel;
                }
                match self.spec.problem(&self.existing) {
                    Some(problem) => self.error = problem,
                    None => return FormResult::Create(Box::new(self.spec.clone())),
                }
            }
            KeyCode::Left | KeyCode::Right => {
                let step = if key.code == KeyCode::Right { 1 } else { -1 };
                match self.focus {
                    Field::Project if !self.repos.is_empty() => {
                        let n = self.repos.len() as isize;
                        let i = self
                            .repos
                            .iter()
                            .position(|r| r.name == self.spec.project)
                            .unwrap_or(0) as isize;
                        let repo = &self.repos[(i + step).rem_euclid(n) as usize];
                        self.spec.project = repo.name.clone();
                        self.spec.repo = Some(repo.clone());
                        let max = self.spec.max_slug();
                        self.spec.slug.truncate(max);
                    }
                    Field::Project => {}
                    Field::Agent => self.cycle_agent(step),
                    Field::Create => self.focus = Field::Cancel,
                    Field::Cancel => self.focus = Field::Create,
                    Field::Task => {}
                }
            }
            KeyCode::Backspace if self.focus == Field::Task => {
                self.spec.slug.pop();
            }
            KeyCode::Char('u') if ctrl && self.focus == Field::Task => {
                self.spec.slug.clear();
            }
            KeyCode::Char(c)
                if self.focus == Field::Task
                    && !ctrl
                    && !key.modifiers.contains(KeyModifiers::ALT)
                    && (' '..='~').contains(&c) =>
            {
                let c = match c.to_ascii_lowercase() {
                    ' ' | '_' => '-',
                    c => c,
                };
                if !(c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-') {
                    return FormResult::Beep;
                }
                if self.spec.slug.len() >= self.spec.max_slug() {
                    self.error = format!(
                        "Task names are limited to {} characters",
                        self.spec.max_slug()
                    );
                } else {
                    self.spec.slug.push(c);
                }
            }
            _ => {}
        }
        FormResult::Continue
    }

    fn inner_width(&self) -> usize {
        let project_w = self.repos.iter().map(|r| r.name.len()).max().unwrap_or(6);
        let agent_w = self
            .agents
            .iter()
            .map(|a| a.name.len())
            .chain([text_len(NO_AGENT)])
            .max()
            .unwrap();
        [
            text_len(FOOTER) + 2,
            LABEL_W + 4 + project_w + 4,
            LABEL_W + 4 + agent_w + 4,
            LABEL_W + 4 + MAX_NAME_LEN + 10,
        ]
        .into_iter()
        .max()
        .unwrap()
    }

    /// Choose the agent `step` places away among the agents and no agent
    /// (last), wrapping around.
    fn cycle_agent(&mut self, step: isize) {
        let n = self.agents.len() as isize + 1;
        let i = if self.spec.no_agent {
            n - 1
        } else {
            self.agents
                .iter()
                .position(|a| a.name == self.spec.agent_name)
                .unwrap_or(0) as isize
        };
        match self.agents.get((i + step).rem_euclid(n) as usize) {
            Some(agent) => {
                self.spec.no_agent = false;
                self.spec.agent_name = agent.name.clone();
                self.spec.agent = Some(agent.clone());
            }
            None => {
                self.spec.no_agent = true;
                self.spec.agent_name.clear();
                self.spec.agent = None;
            }
        }
    }

    pub fn render(&self, frame: &mut Frame) {
        let inner_w = self.inner_width();
        let Some(win) = draw_frame(frame, 10, inner_w, TITLE, FOOTER) else {
            return;
        };
        let focused = |field| {
            if self.focus == field {
                highlight()
            } else {
                Style::new()
            }
        };
        let label_style = |field| {
            if self.focus == field {
                bold()
            } else {
                Style::new()
            }
        };
        let (x, vx) = (3u16, 3 + LABEL_W as u16);
        let buf = frame.buffer_mut();

        put(buf, win, 2, x, "Project", label_style(Field::Project));
        let project = format!("‹ {} ›", self.spec.project);
        put(buf, win, 2, vx, &project, focused(Field::Project));

        put(buf, win, 3, x, "Task", label_style(Field::Task));
        let mut task = self.spec.slug.clone();
        while task.len() < self.spec.max_slug() {
            task.push('_');
        }
        put(buf, win, 3, vx, &task, focused(Field::Task));

        put(buf, win, 4, x, "Agent", label_style(Field::Agent));
        let agent = if self.spec.no_agent {
            NO_AGENT
        } else {
            &self.spec.agent_name
        };
        put(
            buf,
            win,
            4,
            vx,
            &format!("‹ {agent} ›"),
            focused(Field::Agent),
        );

        put(buf, win, 6, x, "Sandbox", dim());
        let name = self.spec.name();
        let info = format!("{name}  ({}/{MAX_NAME_LEN})", name.len());
        put(buf, win, 6, vx, &info, dim());

        let buttons = [(Field::Create, "[ Create ]"), (Field::Cancel, "[ Cancel ]")];
        let total: usize = buttons.iter().map(|(_, b)| b.len()).sum::<usize>() + 3;
        let mut bx = super::centered(inner_w + 2, total);
        for (field, text) in buttons {
            put(buf, win, 8, bx, text, focused(field));
            bx += text.len() as u16 + 3;
        }

        if !self.error.is_empty() {
            let ex = super::centered(inner_w + 2, text_len(&self.error));
            put(buf, win, 9, ex, &self.error, bold());
        }

        if self.focus == Field::Task {
            let cursor = Position::new(win.x + vx + self.spec.slug.len() as u16, win.y + 3);
            if win.contains(cursor) {
                frame.set_cursor_position(cursor);
            }
        }
    }
}

/// Run the form; returns the entered spec, or None if cancelled.
pub fn run(
    terminal: &mut DefaultTerminal,
    spec: Spec,
    existing: HashSet<String>,
    repos: Vec<Repo>,
    agents: Vec<Agent>,
) -> Result<Option<Spec>> {
    let mut form = CreateForm::new(spec, existing, repos, agents);
    loop {
        terminal.draw(|f| form.render(f))?;
        let Some(key) = next_key()? else { continue };
        match form.handle_key(key) {
            FormResult::Continue => {}
            FormResult::Beep => {
                print!("\x07");
                let _ = std::io::stdout().flush();
            }
            FormResult::Cancel => return Ok(None),
            FormResult::Create(spec) => return Ok(Some(*spec)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::test_util::{ch, ctrl, key, render};

    fn agents() -> Vec<Agent> {
        let codex = Agent {
            name: "codex".into(),
            agent_type: crate::agent::AgentType::Codex,
            ..crate::project::test_agent()
        };
        vec![crate::project::test_agent(), codex]
    }

    fn form() -> CreateForm {
        CreateForm::new(
            Spec::default(),
            HashSet::new(),
            vec![crate::project::test_repo()],
            agents(),
        )
    }

    fn type_str(form: &mut CreateForm, s: &str) {
        for c in s.chars() {
            form.handle_key(ch(c));
        }
    }

    #[test]
    fn defaults() {
        let f = form();
        assert_eq!(f.spec.project, "linux-mcp-server");
        assert_eq!(f.spec.agent_name, "claude");
        assert!(!f.spec.no_agent);
        assert_eq!(f.focus, Field::Task);
        // Without agents, the only choice is none.
        let f = CreateForm::new(Spec::default(), HashSet::new(), vec![], vec![]);
        assert!(f.spec.no_agent);
    }

    #[test]
    fn typing() {
        let mut f = form();
        type_str(&mut f, "Fix bug_2");
        assert_eq!(f.spec.slug, "fix-bug-2");
        assert_eq!(f.handle_key(ch('!')), FormResult::Beep);
        f.handle_key(key(KeyCode::Backspace));
        assert_eq!(f.spec.slug, "fix-bug-");
        f.handle_key(ctrl('u'));
        assert_eq!(f.spec.slug, "");
    }

    #[test]
    fn length_limit() {
        let mut f = form();
        type_str(&mut f, &"a".repeat(15));
        assert!(f.error.is_empty());
        f.handle_key(ch('b'));
        assert_eq!(f.spec.slug.len(), 15);
        assert!(f.error.contains("limited to 15"));
    }

    #[test]
    fn navigation_and_submit() {
        let mut f = form();
        assert!(matches!(
            f.handle_key(key(KeyCode::Enter)),
            FormResult::Continue
        ));
        assert_eq!(f.error, "A task name is required");
        type_str(&mut f, "task");
        f.handle_key(key(KeyCode::Tab));
        assert_eq!(f.focus, Field::Agent);
        f.handle_key(key(KeyCode::Right));
        assert_eq!(f.spec.agent_name, "codex");
        f.handle_key(key(KeyCode::Right));
        assert!(f.spec.no_agent);
        assert_eq!(f.spec.agent, None);
        f.handle_key(key(KeyCode::Right));
        assert_eq!(f.spec.agent_name, "claude");
        f.handle_key(key(KeyCode::Left));
        f.handle_key(key(KeyCode::Left));
        assert_eq!(f.spec.agent_name, "codex");
        assert!(!f.spec.no_agent);
        f.handle_key(key(KeyCode::Up));
        f.handle_key(key(KeyCode::Up));
        assert_eq!(f.focus, Field::Project);
        f.handle_key(key(KeyCode::Up));
        assert_eq!(f.focus, Field::Cancel);
        assert_eq!(f.handle_key(key(KeyCode::Enter)), FormResult::Cancel);
        f.handle_key(key(KeyCode::Left));
        assert_eq!(f.focus, Field::Create);
        let FormResult::Create(spec) = f.handle_key(key(KeyCode::Enter)) else {
            panic!("expected create");
        };
        assert_eq!(spec.name(), "mcp-task");
        assert_eq!(spec.agent.unwrap().name, "codex");
    }

    #[test]
    fn rejects_existing() {
        let mut f = CreateForm::new(
            Spec::default(),
            ["mcp-x".to_string()].into(),
            vec![crate::project::test_repo()],
            agents(),
        );
        type_str(&mut f, "x");
        f.handle_key(key(KeyCode::Enter));
        assert!(f.error.contains("already exists"));
    }

    #[test]
    fn renders() {
        let mut f = form();
        type_str(&mut f, "demo");
        let screen = render(80, 20, |frame| f.render(frame)).join("\n");
        assert!(screen.contains("New sandbox"));
        assert!(screen.contains("‹ linux-mcp-server ›"));
        assert!(screen.contains("demo___________"));
        assert!(screen.contains("‹ claude ›"));
        assert!(screen.contains("mcp-demo  (8/19)"));
        assert!(screen.contains("[ Create ]"));
    }
}
