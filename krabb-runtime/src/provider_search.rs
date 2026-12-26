//! Tells the model whether its provider's own web search is on, so it can say why when it is not.

use krabb_core::context::{SEARCH_NOTE, search_off};
use krabb_core::types::{Content, Message, Role};

use crate::{Config, access::Grant, permissions, sharing::Principal};

/// Whether the provider's own web search runs in this turn.
pub(crate) struct Search<'a> {
    pub provider: &'a str,
    pub model: &'a str,
    /// Whether the model declares that it can search, or none when its provider tells Krabb
    /// nothing about its models.
    pub offered: Option<bool>,
    /// What forbids it here, with the fix, or none when the turn may search.
    pub denied: Option<String>,
}

impl Search<'_> {
    fn text(&self) -> String {
        let Self { provider, model, .. } = self;

        let model = if *model == "default" {
            format!("the default model of {provider}")
        } else {
            format!("{model} from {provider}")
        };

        match (self.offered, &self.denied) {
            (Some(true), None) => {
                "Web search: on. Your provider searches by itself when a request needs it.".into()
            }

            (None, None) => format!(
                "Web search: allowed. {provider} does not tell Krabb whether its models search by \
                 themselves. When a request needs a search and you cannot run one, say so in one \
                 sentence. Never present what you already know as searched."
            ),

            (Some(true) | None, Some(denied)) => search_off(denied),

            (Some(false), None) => search_off(&format!(
                "{model} offers none. Fix: choose a model that does, with `/model`."
            )),

            // Allowing it alone would change nothing, so both steps are named at once.
            (Some(false), Some(denied)) => search_off(&format!(
                "{model} offers none, so it takes a model that does, chosen with `/model`. It is \
                 not allowed here either: {denied}"
            )),
        }
    }

    /// Puts the note into MESSAGES of SESSION, in place of the one from the step before. It
    /// depends on who asks, so it follows the texts that are the same for everybody, which a
    /// provider can then still take from its cache.
    pub(crate) fn tell(&self, messages: &mut Vec<Message>, session: &str) {
        messages.retain(|message| message.id != SEARCH_NOTE);

        messages.insert(
            permissions::position(messages),
            Message {
                id: SEARCH_NOTE.into(),
                session: session.into(),
                role: Role::System,
                sender: None,
                content: vec![Content::Text { text: self.text() }],
            },
        );
    }
}

/// What forbids web search for SOURCE under GRANT, with the narrowest setting that allows it and
/// whom else that opens it to, or none when `access::searches` allows it.
pub(crate) fn denied(
    config: &Config,
    source: Option<&Principal>,
    grant: Option<&Grant>,
) -> Option<String> {
    if crate::access::searches(config, source, grant) {
        return None;
    }

    let section = source.and_then(|source| match source {
        Principal::Channel(id) => Some(format!("channels.{id}")),
        Principal::Client(id) => Some(format!("clients.{id}")),
        Principal::Agent(_) => None,
    });

    // Without presets there are no roles, and naming one would bring them in for everybody.
    let role = grant.filter(|grant| !grant.legacy).map(|grant| grant.role);

    let (why, key, opens) = match (section, role) {
        (Some(section), Some(role)) => (
            format!("the {role} role may not search here."),
            format!("{section}.roles.{role}.search"),
            format!("everybody with the {role} role here"),
        ),

        (Some(section), None) => (
            format!("it is not allowed in [{section}]."),
            format!("{section}.search"),
            "everybody here".into(),
        ),

        // An agent has no section, so only the role it runs with can allow it.
        (None, role) => {
            let role = role.unwrap_or(crate::access::Role::Member);

            (
                format!("the {role} role may not search."),
                format!("roles.{role}.search"),
                format!(
                    "everybody with the {role} role, in every channel and client that does not \
                     set its own"
                ),
            )
        }
    };

    Some(format!(
        "{why} Fix: `krabb config set {key}=true --force`, which only the owner can do. It opens \
         web search to {opens}."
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
    fn a_refusal_names_the_narrowest_setting_that_allows_it() {
        let people = "[channels.telegram]\nowner = \"1\"\nmember = [\"2\"]\n";
        let preset = |text: &str| format!("preset = \"standard\"\n{people}{text}");

        assert_eq!(reason(&preset(""), "1"), None);

        for (text, sender, role) in [
            ("", "2", "member"),
            ("", "9", "guest"),
            ("search = false\n", "1", "owner"),
            ("search = true\n[roles.member]\nsearch = false\n", "2", "member"),
            ("search = true\n[channels.telegram.roles.member]\nsearch = false\n", "2", "member"),
        ] {
            let told = reason(&preset(text), sender).unwrap();
            let key = format!("channels.telegram.roles.{role}.search");

            assert!(told.contains(&format!("`krabb config set {key}=true --force`")), "{told}");
            assert!(told.ends_with(&format!("everybody with the {role} role here.")), "{told}");

            // What it names has to work, and for nobody of another role.
            let mut table: toml::Table = toml::from_str(&preset(text)).unwrap();
            let mut place = &mut table;

            for part in ["channels", "telegram", "roles", role] {
                place = place
                    .entry(part)
                    .or_insert_with(|| toml::Table::new().into())
                    .as_table_mut()
                    .unwrap();
            }

            place.insert("search".into(), true.into());

            let fixed = toml::to_string(&table).unwrap();

            for other in ["1", "2", "9"] {
                let before = reason(&preset(text), other);
                let after = reason(&fixed, other);

                assert_eq!(after, before.filter(|_| other != sender), "{text} {other}");
            }
        }

        assert_eq!(reason(&preset("search = true\n"), "2"), None);

        // Without presets, naming a role would bring them in for everybody.
        let told = reason("[channels.telegram]\nsearch = false\n", "9").unwrap();

        assert!(told.contains("`krabb config set channels.telegram.search=true --force`"));
        assert!(told.ends_with("everybody here."), "{told}");
    }

    #[test]
    fn a_client_and_an_agent_are_told_what_applies_to_them() {
        let config = config(
            "preset = \"standard\"\n[clients.partner]\nsearch = false\n[clients.other]\n\
             search = true\n",
        );

        let ask = |source: Principal| {
            let grant = crate::access::turn(&config, source.clone(), "tui", None);

            (grant.role, denied(&config, Some(&source), Some(&grant)))
        };

        assert_eq!(ask(Principal::Client("other".into())).1, None);

        let (role, told) = ask(Principal::Client("partner".into()));
        let told = told.unwrap();

        assert!(told.contains(&format!("clients.partner.roles.{role}.search=true")), "{told}");

        let (role, told) = ask(Principal::Agent("travel".into()));
        let told = told.unwrap();

        assert_eq!(role, crate::access::Role::Member);
        assert!(told.contains("`krabb config set roles.member.search=true --force`"), "{told}");
        assert!(told.contains("in every channel and client"), "{told}");
    }

    #[test]
    fn the_note_says_what_is_missing_and_replaces_the_one_before() {
        let message = |id: &str, role| Message {
            id: id.into(),
            session: "chat".into(),
            role,
            sender: None,
            content: Vec::new(),
        };

        let constant = ["krabb-task", "krabb-communication", "krabb-context-permissions"];

        let mut messages = constant.map(|id| message(id, Role::System)).to_vec();

        messages.push(message("visible-policies", Role::System));
        messages.push(message("question", Role::User));

        let mut tell = |offered: Option<bool>, denied: Option<&str>| {
            let search = Search {
                provider: "openai",
                model: "gpt-4.1-nano",
                offered,
                denied: denied.map(str::to_owned),
            };

            search.tell(&mut messages, "chat");

            assert_eq!(messages.len(), 6, "one note at a time");
            assert_eq!(messages[3].id, SEARCH_NOTE, "after everything that is always the same");

            messages[3].content[0].render()
        };

        let on = tell(Some(true), None);

        assert!(on.contains("Web search: on") && !on.contains("Do not use another"), "{on}");

        let unknown = tell(None, None);

        assert!(unknown.contains("does not tell Krabb"), "{unknown}");
        assert!(!unknown.contains("offers none") && !unknown.contains("off"), "{unknown}");

        let refused = tell(Some(true), Some("it is not allowed. Fix: allow it."));

        assert!(refused.contains("off, because it is not allowed. Fix: allow it."), "{refused}");
        assert_eq!(tell(None, Some("it is not allowed. Fix: allow it.")), refused);

        let missing = tell(Some(false), None);

        assert!(missing.contains("because gpt-4.1-nano from openai offers none"), "{missing}");
        assert!(missing.contains("`/model`"), "{missing}");

        let both = tell(Some(false), Some("it is not allowed. Fix: allow it."));

        assert!(both.contains("offers none") && both.contains("Fix: allow it."), "{both}");

        for off in [refused, missing, both] {
            assert!(off.contains("Do not use another search service in its place"), "{off}");
        }
    }
}
