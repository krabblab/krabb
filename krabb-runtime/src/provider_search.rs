//! Tells the model whether its provider's own web search is on, so it can say why when it is not.

use krabb_core::types::{Content, Message, Role};

use crate::{Config, access::Grant, sharing::Principal};

const ID: &str = "krabb-web-search";

/// What to do about a request that needs a search when there is none.
const WITHOUT: &str = "When a request needs a web search, say in one sentence that it is off and why, with the fix, \
     then answer what you can without it. Never present what you already know as searched. Do not \
     use another search service in its place, such as a search engine opened with a fetch tool or \
     the shell, unless the person asks for that one. A search tool listed among your tools is fine, \
     since the owner installed it.";

/// Whether the provider's own web search runs in this turn.
pub(crate) struct Search<'a> {
    pub provider: &'a str,
    pub model: &'a str,
    /// Whether the model declares that it can search.
    pub offered: bool,
    /// What forbids it here, with the fix, or none when the turn may search.
    pub denied: Option<String>,
}

impl Search<'_> {
    fn text(&self) -> String {
        let model = if self.model == "default" {
            format!("the default model of {}", self.provider)
        } else {
            format!("{} from {}", self.model, self.provider)
        };

        match (self.offered, &self.denied) {
            (true, None) => {
                "Web search: on. Your provider searches by itself when a request needs it.".into()
            }

            (true, Some(denied)) => format!("Web search: off, because {denied} {WITHOUT}"),

            (false, None) => format!(
                "Web search: off, because {model} offers none. Fix: choose a model that does, with \
                 `/model`. {WITHOUT}"
            ),

            // Allowing it alone would change nothing, so both steps are named at once.
            (false, Some(denied)) => format!(
                "Web search: off, because {model} offers none, so it takes a model that does, \
                 chosen with `/model`. It is not allowed here either: {denied} {WITHOUT}"
            ),
        }
    }

    /// Puts the note first in MESSAGES of SESSION, in place of the one from the step before.
    pub(crate) fn tell(&self, messages: &mut Vec<Message>, session: &str) {
        messages.retain(|message| message.id != ID);

        messages.insert(
            0,
            Message {
                id: ID.into(),
                session: session.into(),
                role: Role::System,
                sender: None,
                content: vec![Content::Text { text: self.text() }],
            },
        );
    }
}

/// What forbids web search for SOURCE under GRANT, with the setting that decides it, or none when
/// `access::searches` allows it.
pub(crate) fn denied(
    config: &Config,
    source: Option<&Principal>,
    grant: Option<&Grant>,
) -> Option<String> {
    if crate::access::searches(config, source, grant) {
        return None;
    }

    let role = grant.map(|grant| grant.role);

    let section = source.and_then(|source| match source {
        Principal::Channel(id) => {
            Some((format!("channels.{id}"), config.channels.get(id).map(|place| &place.roles)))
        }

        Principal::Client(id) => {
            Some((format!("clients.{id}"), config.clients.get(id).map(|place| &place.roles)))
        }

        Principal::Agent(_) => None,
    });

    // A role's own setting beats its section's, so changing the section would do nothing.
    if let (Some(grant), Some(role)) = (grant, role)
        && grant.search == Some(false)
    {
        let own = section.as_ref().and_then(|(key, roles)| {
            let setting = roles.as_ref()?.get(&role)?;

            setting.search.map(|_| format!("{key}."))
        });

        let key = format!("{}roles.{role}.search", own.unwrap_or_default());

        return Some(format!(
            "`{key}` is false. Fix: `krabb config set {key}=true --force`, which only the owner \
             can do."
        ));
    }

    let Some((key, _)) = section else {
        let role = role.unwrap_or(crate::access::Role::Member);

        return Some(format!(
            "the {role} role may not search. Fix: `search = true` in `[roles.{role}]` of \
             config.toml, which only the owner can do."
        ));
    };

    Some(format!(
        "it is not allowed in [{key}]. Fix: `krabb config set {key}.search=true --force`, which \
         only the owner can do."
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(text: &str) -> Config {
        toml::from_str(text).unwrap()
    }

    fn reason(text: &str, sender: &str) -> Option<String> {
        let config = config(text);
        let source = Principal::Channel("telegram".into());
        let event = serde_json::json!({"private": true, "sender": sender});
        let grant = crate::access::event_grant(&config, "telegram", &event);

        denied(&config, Some(&source), Some(&grant))
    }

    #[test]
    fn a_refusal_names_the_setting_that_decides_it() {
        let people = "[channels.telegram]\nowner = \"1\"\nmember = [\"2\"]\n";
        let member = |text: &str| reason(&format!("preset = \"standard\"\n{text}"), "2");

        assert_eq!(reason(&format!("preset = \"standard\"\n{people}"), "1"), None);

        let text = member(people).unwrap();

        assert!(text.contains("`krabb config set channels.telegram.search=true --force`"));

        // The section allows it, and the role's own setting still wins.
        for (role, key) in [
            ("[roles.member]\nsearch = false\n", "roles.member.search"),
            (
                "[channels.telegram.roles.member]\nsearch = false\n",
                "channels.telegram.roles.member.search",
            ),
        ] {
            let text = member(&format!("{people}search = true\n{role}")).unwrap();

            assert!(text.contains(&format!("`krabb config set {key}=true --force`")), "{text}");
        }

        assert_eq!(member(&format!("{people}search = true\n")), None);
    }

    #[test]
    fn the_note_says_what_is_missing_and_replaces_the_one_before() {
        let mut messages = Vec::new();

        let mut tell = |offered: bool, denied: Option<&str>| {
            let search = Search {
                provider: "openai",
                model: "gpt-4.1-nano",
                offered,
                denied: denied.map(str::to_owned),
            };

            search.tell(&mut messages, "chat");

            assert_eq!(messages.len(), 1, "one note at a time");

            messages[0].content[0].render()
        };

        let on = tell(true, None);

        assert!(on.contains("Web search: on") && !on.contains(WITHOUT), "{on}");

        let refused = tell(true, Some("it is not allowed. Fix: allow it."));

        assert!(refused.contains("off, because it is not allowed. Fix: allow it."), "{refused}");

        let missing = tell(false, None);

        assert!(missing.contains("because gpt-4.1-nano from openai offers none"), "{missing}");
        assert!(missing.contains("`/model`"), "{missing}");

        let both = tell(false, Some("it is not allowed. Fix: allow it."));

        assert!(both.contains("offers none") && both.contains("Fix: allow it."), "{both}");

        for off in [refused, missing, both] {
            assert!(off.contains("Do not use another search service in its place"), "{off}");
        }
    }
}
