//! The input history the composer recalls and the commands that manage it.

use super::*;

impl App {
    pub(super) fn remember_input(&mut self, value: &str) {
        self.history.push(value.to_owned());

        if self.history.len() > INPUT_HISTORY_LIMIT {
            self.history.remove(0);
        }

        self.history_draft.clear();

        if let Some(path) = &self.history_path
            && let Err(error) = super::super::data::save_history(path, &self.history)
        {
            self.status = format!("Input history was not saved: {error}");
        }
    }

    pub(super) fn history_command(&mut self, command: &str) -> String {
        let mut parts = command.split_whitespace();
        let _ = parts.next();
        let action = parts.next().unwrap_or("help");

        if parts.next().is_some() {
            return "Usage: /history [list|clear|help].".into();
        }

        match action {
            "list" => {
                if self.history.is_empty() {
                    return "Input history is empty.".into();
                }

                let entries = self
                    .history
                    .iter()
                    .enumerate()
                    .map(|(index, entry)| {
                        let entry = entry.replace('\n', " ↵ ").replace('\r', "");
                        let mut clipped = entry.chars().take(160).collect::<String>();

                        if clipped.chars().count() < entry.chars().count() {
                            clipped.push('…');
                        }

                        format!("{:>3}  {clipped}", index + 1)
                    })
                    .collect::<Vec<_>>();

                format!("Input history ({}):\n{}", entries.len(), entries.join("\n"))
            }

            "clear" => {
                if let Some(path) = &self.history_path
                    && let Err(error) = super::super::data::save_history(path, &[])
                {
                    return format!("Input history could not be cleared: {error}");
                }

                self.history.clear();
                self.history_index = None;
                self.history_draft.clear();
                "Input history cleared.".into()
            }

            "help" => format!(
                "Manage saved input history.\n\nCommands:\n{}",
                super::super::format_help_rows(&[
                    ("/history list", "List saved inputs."),
                    ("/history clear", "Clear saved input history."),
                    ("/history help", "Show this help."),
                ])
            ),
            _ => "Usage: /history [list|clear|help].".into(),
        }
    }

    pub(super) fn history_up(&mut self) {
        if self.history.is_empty() {
            return;
        }

        let index = self.history_index.unwrap_or_else(|| {
            self.history_draft = self.input.iter().collect();
            self.history.len()
        });

        // Tabs share one history, so another tab may have cleared it under this one's place.
        let index = index.min(self.history.len()).saturating_sub(1);
        self.history_index = Some(index);
        self.input = self.history[index].chars().collect();
        self.cursor = self.input.len();
    }

    pub(super) fn history_down(&mut self) {
        let Some(index) = self.history_index else {
            return;
        };

        if index + 1 >= self.history.len() {
            self.history_index = None;
            self.input = self.history_draft.chars().collect();
        } else {
            self.history_index = Some(index + 1);
            self.input = self.history[index + 1].chars().collect();
        }

        self.cursor = self.input.len();
    }
}
