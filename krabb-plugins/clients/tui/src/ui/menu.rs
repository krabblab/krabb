//! The settings menu: a list above the composer whose choices run ordinary typed commands.

use super::*;
use crate::settings::Step;

/// Choices shown at once; longer lists scroll with the selection.
const ROWS: usize = 8;

/// What Enter does on an entry.
#[derive(Clone, Debug, PartialEq)]
enum Choice {
    /// Shows a menu that is ready.
    Open(Menu),
    /// Asks PROVIDER for its models, then shows them for the command PREFIX.
    Models { provider: String, prefix: String },
    /// Runs a command as if it were typed.
    Run(String),
    /// Puts the start of a command in the composer, for a value only the person knows.
    Fill(String),
    /// Goes back without changing anything.
    Back,
}

#[derive(Clone, Debug, PartialEq)]
struct Entry {
    label: String,
    detail: String,
    choice: Choice,
}

fn entry(label: impl Into<String>, detail: impl Into<String>, choice: Choice) -> Entry {
    Entry { label: label.into(), detail: detail.into(), choice }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Menu {
    pub(super) title: String,
    /// Text above the choices, such as a risk to accept or why nothing can be chosen.
    intro: String,
    entries: Vec<Entry>,
    selected: usize,
    parent: Option<Box<Menu>>,
}

/// What the loop asks the daemon for on the menu's behalf, away from drawing and keys.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Request {
    Settings,
    Models { provider: String, prefix: String },
}

/// A reply for the menu, with the ticket of the request that asked for it.
pub(super) struct Loaded {
    pub(super) ticket: u64,
    pub(super) request: Request,
    pub(super) result: krabb_core::Result<serde_json::Value>,
}

/// What a key asked the caller to do once the menu handled it.
#[derive(Debug, PartialEq)]
pub(super) enum Outcome {
    Nothing,
    Run(String),
}

impl Menu {
    fn notice(title: &str, intro: impl Into<String>) -> Self {
        Self { title: title.into(), intro: intro.into(), ..Self::default() }
    }

    fn lines(&self, width: u16) -> Vec<String> {
        let width = usize::from(width.saturating_sub(2)).max(1);

        let wrap = |line: &str| {
            let segments = [(line.to_owned(), Style::default())];

            wrap_styled_segments(&segments, width)
                .lines
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
        };

        self.intro.lines().flat_map(wrap).collect()
    }

    pub(super) fn rows(&self, width: u16) -> u16 {
        let rows = self.lines(width).len() + self.entries.len().min(ROWS);

        u16::try_from(rows).unwrap_or(u16::MAX)
    }

    pub(super) fn keys(&self) -> Vec<(&'static str, &'static str)> {
        let back = if self.parent.is_some() { ("Esc", "Back") } else { ("Esc", "Close") };

        if self.entries.is_empty() {
            return vec![back];
        }

        vec![("↑/↓", "Move"), ("Enter", "Choose"), back]
    }

    pub(super) fn draw(&self, frame: &mut ratatui::Frame<'_>, area: Rect, themed: bool) {
        let style = |style: Style| if themed { style } else { Style::default() };

        let quiet = style(Style::default().fg(Color::DarkGray));

        let mut lines = self
            .lines(area.width)
            .into_iter()
            .map(|line| Line::from(vec![Span::styled("▌ ", quiet), Span::raw(line)]))
            .collect::<Vec<_>>();

        // A short window gives the choices what the text leaves, and always the selected one.
        let room = usize::from(area.height).saturating_sub(lines.len()).clamp(1, ROWS);

        lines.truncate(usize::from(area.height).saturating_sub(room.min(self.entries.len())));

        let first = (self.selected + 1).saturating_sub(room);

        for (index, entry) in self.entries.iter().enumerate().skip(first).take(room) {
            let selected = index == self.selected;

            let label = match selected {
                true if themed => Style::default().fg(ACCENT_COLOR).add_modifier(Modifier::BOLD),
                true => Style::default().add_modifier(Modifier::BOLD),
                false => Style::default(),
            };

            let mark = if selected { "› " } else { "  " };

            let mut spans = vec![
                Span::styled("▌ ", quiet),
                Span::styled(format!("{mark}{}", entry.label), label),
            ];

            if !entry.detail.is_empty() {
                spans.push(Span::styled(format!("  {}", entry.detail), quiet));
            }

            lines.push(Line::from(spans));
        }

        frame.render_widget(Paragraph::new(lines), area);
    }
}

impl App {
    /// Opens the settings menu, empty until the daemon answers.
    pub(super) fn open_settings(&mut self) {
        self.menu = Some(Menu::notice("Settings", "Loading settings."));
        self.ask_menu(Request::Settings);
    }

    /// Asks the loop for REQUEST under a new ticket, so a late reply to an older one is dropped.
    fn ask_menu(&mut self, request: Request) {
        self.menu_ticket += 1;
        self.menu_request = Some(request);
    }

    pub(super) fn menu_key(&mut self, code: KeyCode) -> Outcome {
        let Some(menu) = self.menu.as_mut() else { return Outcome::Nothing };

        let last = menu.entries.len().saturating_sub(1);

        match code {
            KeyCode::Up => menu.selected = menu.selected.saturating_sub(1),
            KeyCode::Down => menu.selected = (menu.selected + 1).min(last),
            KeyCode::Home => menu.selected = 0,
            KeyCode::End => menu.selected = last,
            KeyCode::Esc => self.menu_back(),
            KeyCode::Enter => return self.menu_choose(),

            _ => {}
        }

        Outcome::Nothing
    }

    fn menu_back(&mut self) {
        self.menu = self.menu.take().and_then(|menu| menu.parent).map(|parent| *parent);
        self.menu_ticket += 1;
        self.menu_request = None;
    }

    fn menu_choose(&mut self) -> Outcome {
        let Some(menu) = self.menu.take() else { return Outcome::Nothing };

        let Some(choice) = menu.entries.get(menu.selected).map(|entry| entry.choice.clone()) else {
            self.menu = Some(menu);
            return Outcome::Nothing;
        };

        match choice {
            Choice::Run(command) => return Outcome::Run(command),

            Choice::Fill(command) => {
                self.input = command.chars().collect();
                self.cursor = self.input.len();
            }

            Choice::Open(next) => {
                self.menu = Some(Menu { parent: Some(Box::new(menu)), ..next });
            }

            Choice::Models { provider, prefix } => {
                let next = Menu::notice("Model", format!("Asking {provider} for its models."));

                self.menu = Some(Menu { parent: Some(Box::new(menu)), ..next });
                self.ask_menu(Request::Models { provider, prefix });
            }

            Choice::Back => {
                self.menu = Some(menu);
                self.menu_back();
            }
        }

        Outcome::Nothing
    }

    /// Fills the open menu with LOADED, unless the person has moved on since asking.
    pub(super) fn menu_loaded(&mut self, loaded: Loaded) {
        if let (Request::Settings, Ok(value)) = (&loaded.request, &loaded.result) {
            self.checklist = crate::settings::steps(value);
        }

        if loaded.ticket != self.menu_ticket {
            return;
        }

        let Some(menu) = self.menu.take() else { return };

        let next = match (loaded.request, loaded.result) {
            (Request::Settings, Ok(value)) => settings(&value),
            (Request::Models { prefix, .. }, Ok(value)) => models(&value, &prefix),

            // A provider that cannot list its models still takes one the person knows.
            (Request::Models { prefix, .. }, Err(_)) => models(&serde_json::Value::Null, &prefix),

            (Request::Settings, Err(error)) => {
                Menu::notice("Settings", crate::settings::unavailable(&error))
            }
        };

        self.menu = Some(Menu { parent: menu.parent, ..next });
    }

    /// The steps to show in place of an empty conversation, while any is left. The notice that no
    /// provider is installed leaves it empty, since the steps say so and how to fix it.
    pub(super) fn open_steps(&self) -> Option<&[Step]> {
        let left = self.checklist.iter().any(|step| !step.done);

        let empty = self.transcript.is_empty() || self.transcript == self.startup_notice;

        (left && !self.checklist_hidden && empty).then_some(&self.checklist)
    }
}

fn word(value: &serde_json::Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

fn items(value: &serde_json::Value) -> &[serde_json::Value] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}

fn settings(value: &serde_json::Value) -> Menu {
    let provider = word(&value["provider"]);

    let access = match value["preset"].as_str() {
        Some(preset) => preset.to_owned(),
        None => "not set".into(),
    };

    let model = Choice::Models { provider: provider.clone(), prefix: "/settings model ".into() };

    let mut entries = vec![
        entry("Model", word(&value["model"]), model),
        entry("Provider", provider.clone(), Choice::Open(providers(value, &provider))),
        entry("Access", access, Choice::Open(access_menu(value))),
    ];

    for channel in items(&value["channels"]) {
        let state = if channel["running"] == true { "running" } else { "not running" };

        let id = word(&channel["id"]);

        let menu = channel_menu(channel, &id, &provider);

        entries.push(entry(format!("Channel {id}"), state, Choice::Open(menu)));
    }

    let intro = match (value["restart"] == true, items(&value["channels"]).is_empty()) {
        (true, _) => "Some saved changes wait for a restart: `krabb service restart`.",
        (false, true) => "Add a channel with `krabb init channel` in another terminal.",
        (false, false) => "",
    };

    Menu { title: "Settings".into(), intro: intro.into(), entries, ..Menu::default() }
}

fn providers(value: &serde_json::Value, current: &str) -> Menu {
    let entries = items(&value["providers"])
        .iter()
        .map(word)
        .map(|id| {
            let detail = if id == current { "in use" } else { "" };

            entry(id.clone(), detail, Choice::Run(format!("/settings provider {id}")))
        })
        .collect();

    Menu {
        title: "Provider".into(),
        intro: "Add another with `krabb init provider` in another terminal.".into(),
        entries,
        ..Menu::default()
    }
}

fn access_menu(value: &serde_json::Value) -> Menu {
    let current = value["preset"].as_str();

    let entries = items(&value["presets"])
        .iter()
        .map(|preset| {
            let name = word(&preset["name"]);
            let command = format!("/settings access {name}");

            // Choosing a risky preset shows its risk first, with staying put already selected.
            let choice = match preset["risk"].as_str() {
                Some(risk) => Choice::Open(Menu {
                    title: "Confirm".into(),
                    intro: risk.into(),
                    entries: vec![
                        entry("Keep the current access", "", Choice::Back),
                        entry(
                            format!("Change access to {name}"),
                            "",
                            Choice::Run(format!("{command} confirm")),
                        ),
                    ],
                    ..Menu::default()
                }),

                None => Choice::Run(command),
            };

            let detail = if current == Some(&name) { "in use" } else { "" };

            entry(word(&preset["about"]), detail, choice)
        })
        .collect::<Vec<_>>();

    let selected = items(&value["presets"])
        .iter()
        .position(|preset| preset["name"].as_str() == current)
        .unwrap_or_default();

    Menu {
        title: "Access".into(),
        intro: "How much may Krabb do without asking?".into(),
        entries,
        selected,
        ..Menu::default()
    }
}

fn channel_menu(channel: &serde_json::Value, id: &str, provider: &str) -> Menu {
    let command = format!("/settings channel {id}");
    let owner = channel["owner"].as_str().unwrap_or("not set");
    let model = channel["model"].as_str().unwrap_or("same as everywhere");
    let allow = items(&channel["allow"]);

    let models = Choice::Models { provider: provider.into(), prefix: format!("{command} model ") };

    let mut entries = vec![
        entry("Owner", owner, Choice::Fill(format!("{command} owner "))),
        entry("Model", model, models),
        entry("Allow a group chat", "", Choice::Fill(format!("{command} allow "))),
    ];

    if !allow.is_empty() {
        let chats = allow
            .iter()
            .map(word)
            .map(|chat| entry(chat.clone(), "", Choice::Run(format!("{command} remove {chat}"))))
            .collect();

        entries.push(entry(
            "Remove a group chat",
            format!("{} allowed", allow.len()),
            Choice::Open(Menu {
                title: "Remove A Chat".into(),
                intro: "Krabb stops answering in the chat you choose.".into(),
                entries: chats,
                ..Menu::default()
            }),
        ));
    }

    let mut intro = items(&channel["secrets"])
        .iter()
        .map(|secret| {
            let state = match secret["set"].as_bool() {
                Some(true) => "set",
                Some(false) => "not set",
                None => "unknown",
            };

            format!("{}: {state}.", word(&secret["name"]))
        })
        .collect::<Vec<_>>();

    if !intro.is_empty() {
        intro.push(format!("Change secrets with `krabb plugin setup {id}` in another terminal."));

        // A blank line keeps the notes apart from the choices.
        intro.push("\n".into());
    }

    Menu { title: format!("Channel {id}"), intro: intro.join("\n"), entries, ..Menu::default() }
}

fn models(value: &serde_json::Value, prefix: &str) -> Menu {
    let known = items(&value["models"])
        .iter()
        .map(word)
        .filter(|id| crate::valid_model(id))
        .map(|id| entry(id.clone(), "", Choice::Run(format!("{prefix}{id}"))))
        .collect::<Vec<_>>();

    let intro = if known.is_empty() { "The provider listed no models, so type one." } else { "" };

    let mut entries = known;

    entries.push(entry("Type another model", "", Choice::Fill(prefix.into())));

    Menu { title: "Model".into(), intro: intro.into(), entries, ..Menu::default() }
}

/// The checklist as it fills an empty conversation.
pub(super) fn checklist_lines(steps: &[Step], themed: bool) -> Vec<Line<'static>> {
    let style = |style: Style| if themed { style } else { Style::default() };

    let accent = style(Style::default().fg(ACCENT_COLOR).add_modifier(Modifier::BOLD));
    let quiet = style(Style::default().fg(Color::DarkGray));

    let mut lines = vec![Line::styled("▌ Finish Setting Up", accent)];

    for line in crate::settings::checklist(steps) {
        lines.push(match line.strip_prefix("✓ ") {
            Some(rest) => {
                Line::from(vec![Span::styled("✓ ", accent), Span::styled(rest.to_owned(), quiet)])
            }

            None => Line::raw(line),
        });
    }

    lines.push(Line::default());
    lines.push(Line::styled("Hide this list with /setup hide.", quiet));

    lines
}
