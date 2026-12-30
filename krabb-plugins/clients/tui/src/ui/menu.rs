//! The settings and search menus: a list above the composer whose choices run ordinary typed
//! commands.

use super::*;
use crate::settings::Step;

/// Choices shown at once; longer lists scroll with the selection.
const ROWS: usize = 8;

/// What Enter does on an entry.
#[derive(Clone, Debug, PartialEq)]
enum Choice {
    /// Shows a menu that is ready.
    Open(Menu),
    /// Asks a provider for its models, then shows them.
    Models(Models),
    /// Runs a command as if it were typed.
    Run(String),
    /// Shows a message in its conversation.
    Show(Target),
    /// Puts the start of a command in the composer, for a value only the person knows.
    Fill(String),
    /// Goes back without changing anything.
    Back,
}

/// A message to bring into view, and the conversation that holds it.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Target {
    pub(super) session: String,
    pub(super) message: String,
    /// Whether the match sits past the part of the message a conversation shows.
    pub(super) cut: bool,
}

/// A list of PROVIDER's models that starts on CURRENT and completes the command PREFIX.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Models {
    pub(super) provider: String,
    prefix: String,
    current: String,
    /// The entry that stops choosing a model here, where one was chosen.
    inherit: bool,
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
    title: String,
    /// Why the last key did nothing, shown until the next one.
    notice: String,
    /// Text above the choices, such as a risk to accept or why nothing can be chosen.
    intro: String,
    entries: Vec<Entry>,
    selected: usize,
    parent: Option<Box<Menu>>,
    /// Every choice of a list that typing narrows, and what is typed. Other menus ignore letters.
    every: Vec<Entry>,
    typed: String,
    /// Whether the text above names a risk, which must be readable in full to accept it.
    risky: bool,
}

/// What the loop asks the daemon for on the menu's behalf, away from drawing and keys.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Request {
    Settings,
    Models(Models),
    Search(String),
}

/// A reply for the menu, with the ticket of the request that asked for it.
pub(super) struct Loaded {
    pub(super) ticket: u64,
    pub(super) request: Request,
    pub(super) result: krabb_core::Result<serde_json::Value>,
}

impl Menu {
    fn notice(title: &str, intro: impl Into<String>) -> Self {
        Self { title: title.into(), intro: intro.into(), ..Self::default() }
    }

    /// The title, with the place in a list too long to show at once.
    pub(super) fn heading(&self) -> String {
        let title = match self.typed.as_str() {
            "" => self.title.clone(),
            typed => format!("{}: {typed}", self.title),
        };

        if self.entries.len() <= ROWS {
            return title;
        }

        format!("{title} {} of {}", self.selected + 1, self.entries.len())
    }

    /// Shows the choices whose model holds what is typed, and always those that are no model.
    fn narrow(&mut self) {
        let part = self.typed.to_lowercase();

        let fits = |entry: &&Entry| {
            !crate::valid_model(&entry.label) || entry.label.to_lowercase().contains(&part)
        };

        self.entries = self.every.iter().filter(fits).cloned().collect();

        // Without a match, Enter goes on typing and never picks the choice that takes a model away.
        let is_next = |entry: &Entry| {
            crate::valid_model(&entry.label) || matches!(entry.choice, Choice::Fill(_))
        };

        self.selected = self.entries.iter().position(is_next).unwrap_or(0);

        // What was typed so far is the start of a name that no list has.
        for entry in &mut self.entries {
            if let Choice::Fill(command) = &mut entry.choice {
                command.push_str(&self.typed);
            }
        }
    }

    /// Starts on the entry labelled CURRENT and marks it.
    fn starting_at(mut self, current: &str) -> Self {
        if let Some(index) = self.entries.iter().position(|entry| entry.label == current) {
            self.entries[index].detail = "in use".into();
            self.selected = index;
        }

        self
    }

    pub(super) fn wrapped(text: &str, width: u16) -> Vec<String> {
        let width = usize::from(width.saturating_sub(2)).max(1);

        let wrap = |line: &str| {
            let segments = [(line.to_owned(), Style::default())];

            wrap_styled_segments(&segments, width)
                .lines
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
        };

        text.lines().flat_map(wrap).collect()
    }

    pub(super) fn rows(&self, width: u16) -> u16 {
        let text =
            Self::wrapped(&self.notice, width).len() + Self::wrapped(&self.intro, width).len();
        let rows = text + self.entries.len().min(ROWS);

        u16::try_from(rows).unwrap_or(u16::MAX)
    }

    pub(super) fn keys(&self) -> Vec<(&'static str, &'static str)> {
        let back = if self.parent.is_some() { ("Esc", "Back") } else { ("Esc", "Close") };

        if self.entries.is_empty() {
            return vec![back];
        }

        if self.every.is_empty() {
            return vec![("↑/↓", "Move"), ("Enter", "Choose"), back];
        }

        vec![("↑/↓", "Move"), ("a-z", "Search"), ("Enter", "Choose"), back]
    }

    /// Draws the menu and returns whether all of its text fits in AREA.
    pub(super) fn draw(&self, frame: &mut ratatui::Frame<'_>, area: Rect, themed: bool) -> bool {
        let style = |style: Style| if themed { style } else { Style::default() };

        let quiet = style(Style::default().fg(Color::DarkGray));

        let intro = Self::wrapped(&self.intro, area.width);
        let fits = intro.len() + self.entries.len().min(1) <= usize::from(area.height);

        let mut lines = Self::wrapped(&self.notice, area.width)
            .into_iter()
            .chain(intro)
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

        fits
    }
}

impl App {
    /// Opens the settings menu, empty until the daemon answers.
    pub(super) fn open_settings(&mut self) {
        self.menu = Some(Menu::notice("Settings", "Loading settings."));
        self.ask_menu(Request::Settings);
    }

    /// Lists the messages that hold every word of QUERY, once the daemon finds them.
    pub(super) fn open_search(&mut self, query: &str) {
        self.menu = Some(Menu::notice("Search", format!("Searching for {query}.")));
        self.ask_menu(Request::Search(query.to_owned()));
    }

    /// Asks the loop for REQUEST under a new ticket, so a late reply to an older one is dropped.
    fn ask_menu(&mut self, request: Request) {
        self.menu_ticket += 1;
        self.menu_request = Some(request);
    }

    /// Handles CODE and returns the command it chose. BLOCKED says why none can run right now.
    pub(super) fn menu_key(&mut self, code: KeyCode, blocked: Option<&str>) -> Option<String> {
        let menu = self.menu.as_mut()?;

        menu.notice.clear();

        let last = menu.entries.len().saturating_sub(1);

        match code {
            KeyCode::Up => menu.selected = menu.selected.saturating_sub(1),
            KeyCode::Down => menu.selected = (menu.selected + 1).min(last),
            KeyCode::PageUp => menu.selected = menu.selected.saturating_sub(ROWS),
            KeyCode::PageDown => menu.selected = (menu.selected + ROWS).min(last),
            KeyCode::Home => menu.selected = 0,
            KeyCode::End => menu.selected = last,
            KeyCode::Esc => self.menu_back(),
            KeyCode::Enter => return self.menu_choose(blocked),

            KeyCode::Char(letter) if !menu.every.is_empty() && !letter.is_whitespace() => {
                menu.typed.push(letter);
                menu.narrow();
            }

            KeyCode::Backspace if menu.typed.pop().is_some() => menu.narrow(),

            _ => {}
        }

        None
    }

    fn menu_back(&mut self) {
        self.menu = self.menu.take().and_then(|menu| menu.parent).map(|parent| *parent);
        self.menu_ticket += 1;
        self.menu_request = None;
    }

    fn menu_choose(&mut self, blocked: Option<&str>) -> Option<String> {
        let mut menu = self.menu.take()?;

        let Some(choice) = menu.entries.get(menu.selected).map(|entry| entry.choice.clone()) else {
            self.menu = Some(menu);
            return None;
        };

        match choice {
            Choice::Run(command) => {
                let unread = (menu.risky && !self.menu_fits)
                    .then_some("Make the window taller to read the whole risk first.");

                let Some(reason) = blocked.or(unread) else { return Some(command) };

                menu.notice = reason.into();
                self.menu = Some(menu);
            }

            Choice::Show(target) => {
                if let Some(reason) = blocked {
                    menu.notice = reason.into();
                    self.menu = Some(menu);
                    return None;
                }

                let here = target.session == self.session;
                let command = format!("/session switch {}", session_display_name(&target.session));

                self.target = Some(target);
                self.target_at = None;

                if !here {
                    return Some(command);
                }

                // The next poll sends the whole conversation again, which places the message.
                self.session_revision = None;
            }

            Choice::Fill(command) => {
                self.input = command.chars().collect();
                self.cursor = self.input.len();
            }

            Choice::Open(next) => {
                self.menu = Some(Menu { parent: Some(Box::new(menu)), ..next });
            }

            Choice::Models(models) => {
                let asking = format!("Asking {} for its models.", models.provider);
                let next = Menu::notice("Model", asking);

                self.menu = Some(Menu { parent: Some(Box::new(menu)), ..next });
                self.ask_menu(Request::Models(models));
            }

            Choice::Back => {
                self.menu = Some(menu);
                self.menu_back();
            }
        }

        None
    }

    /// Fills the open menu with LOADED, unless the person has moved on since asking.
    pub(super) fn menu_loaded(&mut self, loaded: Loaded) {
        if let (Request::Settings, Ok(value)) = (&loaded.request, &loaded.result) {
            self.checklist = crate::settings::steps(value, self.missing_provider.as_deref());
        }

        if loaded.ticket != self.menu_ticket {
            return;
        }

        let Some(menu) = self.menu.take() else { return };

        let next = match (loaded.request, loaded.result) {
            (Request::Settings, Ok(value)) => settings(&value),

            (Request::Models(asked), Ok(value)) => {
                let listed = items(&value["models"]);

                let intro = if listed.is_empty() {
                    "The provider listed no models, so type one."
                } else {
                    ""
                };

                models(listed, &asked, intro)
            }

            // A provider that cannot list its models still takes one the person knows.
            (Request::Models(asked), Err(error)) => {
                models(&[], &asked, &crate::settings::unavailable(&error))
            }

            (Request::Search(query), Ok(value)) => found(&value, &query),

            (Request::Search(_), Err(error)) => {
                Menu::notice("Search", crate::settings::unavailable(&error))
            }

            (Request::Settings, Err(error)) => {
                Menu::notice("Settings", crate::settings::unavailable(&error))
            }
        };

        self.menu = Some(Menu { parent: menu.parent, ..next });
    }

    /// The steps to show in place of an empty conversation, while any is left.
    pub(super) fn open_steps(&self) -> Option<&[Step]> {
        let left = self.checklist.iter().any(|step| !step.done);

        (left && !self.checklist_hidden && self.transcript.is_empty()).then_some(&self.checklist)
    }

    /// Why a chosen command cannot run now, in the words the menu shows. ENDED means the
    /// session's connection is gone for the moment.
    pub(super) fn menu_blocked(&self, ended: bool) -> Option<&'static str> {
        if ended {
            return Some("Krabb is reconnecting, so choose again once it is back.");
        }

        let working = self.generation_active
            || self.compaction_active
            || self.session_working
            || !self.pending_interactions.is_empty();

        working.then_some("Krabb is working, so choose again when it finishes.")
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

    let model = Choice::Models(Models {
        provider: provider.clone(),
        prefix: "/settings model ".into(),
        current: word(&value["model"]),
        inherit: false,
    });

    let mut entries = vec![
        entry("Model", word(&value["model"]), model),
        entry("Provider", provider.clone(), Choice::Open(providers(value, &provider))),
        entry("Access", word(&value["access"]), Choice::Open(access_menu(value))),
    ];

    for channel in items(&value["channels"]) {
        let state = if channel["restart"] == true {
            "restart needed"
        } else if channel["closed"] == true {
            "closed"
        } else if channel["running"] == true && channel["groups_only"] == true {
            "groups only"
        } else if channel["running"] == true {
            "running"
        } else {
            "not running"
        };

        let id = word(&channel["id"]);

        let menu = channel_menu(channel, &id);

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
        .map(|id| entry(id.clone(), "", Choice::Run(format!("/settings provider {id}"))))
        .collect();

    Menu {
        title: "Provider".into(),
        intro: "Add another with `krabb init provider` in another terminal.".into(),
        entries,
        ..Menu::default()
    }
    .starting_at(current)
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
                    risky: true,
                    ..Menu::default()
                }),

                None => Choice::Run(command),
            };

            entry(word(&preset["about"]), "", choice)
        })
        .collect::<Vec<_>>();

    let current = items(&value["presets"])
        .iter()
        .find(|preset| preset["name"].as_str() == current)
        .map(|preset| word(&preset["about"]))
        .unwrap_or_default();

    Menu {
        title: "Access".into(),
        intro: "How much may Krabb do without asking?".into(),
        entries,
        ..Menu::default()
    }
    .starting_at(&current)
}

/// A menu that says what an ID is before the composer takes one.
fn typed(title: &str, intro: &str, label: &str, command: String) -> Choice {
    Choice::Open(Menu {
        title: title.into(),
        intro: intro.into(),
        entries: vec![entry(label, "", Choice::Fill(command))],
        ..Menu::default()
    })
}

fn channel_menu(channel: &serde_json::Value, id: &str) -> Menu {
    let command = format!("/settings channel {id}");
    let owner = channel["owner"].as_str().unwrap_or("not set");
    let provider = word(&channel["provider"]);

    let model = match channel["model"].as_str() {
        Some(model) => model.to_owned(),
        None if channel["own_provider"] == true => format!("the default of {provider}"),
        None => "same as everywhere".into(),
    };

    let allow = items(&channel["allow"]);

    let models = Choice::Models(Models {
        provider,
        prefix: format!("{command} model "),
        current: word(&channel["model"]),
        inherit: channel["model"].is_string(),
    });

    let owner_menu = typed(
        "Owner",
        "The owner is the one sender with your full access here.\nUse the sender's ID, such as \
         123456789 on Telegram.",
        "Type the owner's ID",
        format!("{command} owner "),
    );

    let allow_menu = typed(
        "Allow A Chat",
        "Krabb answers in the group chats you allow.\nUse the chat's ID, such as -1001234567890 on \
         Telegram.",
        "Type the chat's ID",
        format!("{command} allow "),
    );

    let mut entries = vec![
        entry("Owner", owner, owner_menu),
        entry("Model", model, models),
        entry("Allow a group chat", "", allow_menu),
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
        .map(|secret| format!("{}: {}.", word(&secret["name"]), word(&secret["state"])))
        .collect::<Vec<_>>();

    if !intro.is_empty() {
        intro.push(format!("Change secrets with `krabb plugin setup {id}` in another terminal."));

        // A blank line keeps the notes apart from the choices.
        intro.push("\n".into());
    }

    Menu { title: format!("Channel {id}"), intro: intro.join("\n"), entries, ..Menu::default() }
}

/// The messages in VALUE that match QUERY, each under its conversation's name.
fn found(value: &serde_json::Value, query: &str) -> Menu {
    let entries = items(&value["items"])
        .iter()
        .map(|item| {
            let session = word(&item["session"]);
            let name = session_display_name(&session).to_owned();
            let speaker = if item["role"] == "user" { "You: " } else { "" };

            let target =
                Target { session, message: word(&item["message"]), cut: item["cut"] == true };

            entry(name, format!("{speaker}{}", word(&item["text"])), Choice::Show(target))
        })
        .collect::<Vec<_>>();

    let intro = match (entries.is_empty(), value["more"] == true) {
        (true, _) => format!("No message matches {query}.\nTry fewer words, or part of one."),
        (false, true) => "Only the newest are shown, so add a word to narrow it.".into(),
        (false, false) => String::new(),
    };

    Menu { title: "Search".into(), intro, entries, ..Menu::default() }
}

/// The LISTED models, under INTRO, for the request that ASKED for them.
fn models(listed: &[serde_json::Value], asked: &Models, intro: &str) -> Menu {
    let prefix = &asked.prefix;

    let mut entries = listed
        .iter()
        .map(word)
        .filter(|id| crate::valid_model(id))
        .map(|id| entry(id.clone(), "", Choice::Run(format!("{prefix}{id}"))))
        .collect::<Vec<_>>();

    if asked.inherit {
        let choice = Choice::Run(format!("{prefix}inherit"));

        entries.push(entry("Use the default model", "", choice));
    }

    entries.push(entry("Type another model", "", Choice::Fill(prefix.clone())));

    let menu = Menu { title: "Model".into(), intro: intro.into(), entries, ..Menu::default() }
        .starting_at(&asked.current);

    // A list that shows at once needs no search.
    let every = if menu.entries.len() > ROWS { menu.entries.clone() } else { Vec::new() };

    Menu { every, ..menu }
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
