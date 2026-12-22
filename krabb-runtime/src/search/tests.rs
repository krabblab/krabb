use super::*;

fn message(id: &str, role: Role, text: &str) -> Message {
    Message {
        id: id.into(),
        session: "fixture".into(),
        role,
        sender: None,
        content: vec![Content::Text { text: text.into() }],
    }
}

/// A store under LABEL's own folder with each conversation and its messages.
fn store(label: &str, conversations: &[(&str, Vec<Message>)]) -> Store {
    let root = crate::tests::test_root(label);

    let mut store = Store::load(root.join("data/sessions/index.json")).unwrap();

    for (id, messages) in conversations {
        store.ensure(*id, "default").unwrap();

        for message in messages {
            store.append(id, message.clone()).unwrap();
        }
    }

    store
}

fn ids(value: &Value) -> Vec<&str> {
    value["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["message"].as_str().unwrap())
        .collect()
}

#[test]
fn every_word_must_be_in_the_message_in_any_order_and_case() {
    let store = store(
        "search-words",
        &[(
            "tui-main",
            vec![
                message("one", Role::User, "How do I renew the Certificate?"),
                message("two", Role::Assistant, "Renew it with certbot."),
                message("three", Role::Assistant, "PERCH\u{c9} NO"),
            ],
        )],
    );

    assert_eq!(ids(&search(&store, "certificate RENEW", "").unwrap()), ["one"]);
    assert_eq!(ids(&search(&store, "renew", "").unwrap()), ["two", "one"]);
    assert_eq!(ids(&search(&store, "perch\u{e9}", "").unwrap()), ["three"]);
    assert!(ids(&search(&store, "renew tomorrow", "").unwrap()).is_empty());

    assert!(search(&store, "  ", "").is_err());
    assert!(search(&store, &"a".repeat(QUERY + 1), "").is_err());
}

#[test]
fn work_other_clients_commands_and_system_replies_stay_out() {
    let mut store = store(
        "search-visibility",
        &[
            (
                "tui-main",
                vec![
                    message("mine", Role::User, "deploy the site"),
                    message("command", Role::User, "/search deploy"),
                    message("tui-system-1", Role::Assistant, "3 deploy results"),
                    message("tool", Role::Tool, "deploy log"),
                ],
            ),
            ("telegram-7", vec![message("chat", Role::User, "deploy it")]),
            ("background", vec![message("work", Role::User, "deploy quietly")]),
        ],
    );

    store.sessions.get_mut("background").unwrap().kind = crate::state::SessionKind::Task;

    assert_eq!(ids(&search(&store, "deploy", "tui-").unwrap()), ["mine"]);

    let every = search(&store, "deploy", "").unwrap();
    let mut every = ids(&every);

    every.sort_unstable();

    assert_eq!(every, ["chat", "mine"]);
}

#[test]
fn results_are_bounded_and_say_when_more_match() {
    let messages = |count: usize| {
        (0..count).map(|index| message(&format!("m{index}"), Role::User, "again")).collect()
    };

    let exact = store("search-exact", &[("tui-main", messages(RESULTS))]);
    let over = store("search-over", &[("tui-main", messages(RESULTS + 1))]);

    assert_eq!(search(&exact, "again", "").unwrap()["more"], false);

    let value = search(&over, "again", "").unwrap();

    assert_eq!((ids(&value).len(), value["more"].as_bool()), (RESULTS, Some(true)));
    assert_eq!(ids(&value)[0], "m50");
    assert!(text(&value).ends_with("Only the newest 50 are shown, so add a word to narrow it."));
}

#[test]
fn an_excerpt_surrounds_the_match_on_one_safe_line() {
    let long = format!("{} needle\n\u{1b}[31mred {}", "a ".repeat(200), "b ".repeat(200));
    let store = store("search-excerpt", &[("tui-main", vec![message("one", Role::User, &long)])]);

    let value = search(&store, "needle", "").unwrap();
    let shown = value["items"][0]["text"].as_str().unwrap();

    assert!(shown.starts_with("...") && shown.ends_with("..."), "{shown}");
    assert!(shown.contains("needle [31mred"), "{shown}");
    assert!(shown.chars().count() <= EXCERPT + 6, "{shown}");
}

#[test]
fn slashes_and_marks_that_are_not_commands_are_found() {
    let texts = ["/etc/hosts is wrong", "!wrong again", "/wrong one", "/status wrong"];

    let messages = || {
        texts
            .iter()
            .enumerate()
            .map(|(index, text)| message(&format!("m{index}"), Role::User, text))
            .collect::<Vec<_>>()
    };

    let store = store("search-slash", &[("telegram-7", messages()), ("tui-main", messages())]);

    let chat = search(&store, "wrong", "telegram-").unwrap();
    let terminal = search(&store, "wrong", "tui-").unwrap();

    assert_eq!(ids(&chat), ["m2", "m1", "m0"]);
    assert_eq!(ids(&terminal), ["m0"]);
}

#[test]
fn an_excerpt_holds_its_match_after_characters_that_grow_in_lowercase() {
    let text = format!("{}needle", "\u{130}".repeat(300));
    let store = store("search-growing", &[("tui-main", vec![message("one", Role::User, &text)])]);

    let value = search(&store, "needle", "").unwrap();

    assert!(value["items"][0]["text"].as_str().unwrap().ends_with("needle"), "{value}");
}

#[test]
fn a_match_deep_in_a_long_message_is_marked_and_opens_whole() {
    let text = format!("{}needle", "log ".repeat(6000));

    let store = store(
        "search-deep",
        &[(
            "tui-main",
            vec![message("long", Role::User, &text), message("two", Role::User, &text)],
        )],
    );

    assert_eq!(search(&store, "needle", "").unwrap()["items"][0]["cut"], true);
    assert_eq!(search(&store, "log", "").unwrap()["items"][0]["cut"], false);
    assert_eq!(search(&store, "log needle", "").unwrap()["items"][0]["cut"], true);

    let part = around(&store.sessions["tui-main"], "long").unwrap();
    let value = crate::ipc::detail_around(&part, "long");
    let shown = |index: usize| value["messages"][index]["content"][0]["text"].as_str().unwrap();

    assert_eq!(shown(0), text);
    assert!(!shown(1).contains("needle"));
}

#[test]
fn a_match_in_a_later_text_is_not_marked_when_every_text_is_whole() {
    let mut found = message("files", Role::User, &"log ".repeat(2500));

    found.content.push(Content::Text { text: format!("{}needle", "row ".repeat(2500)) });

    let store = store("search-texts", &[("tui-main", vec![found])]);

    assert_eq!(search(&store, "needle", "").unwrap()["items"][0]["cut"], false);
}

#[test]
fn a_message_opens_with_the_few_around_it() {
    let messages =
        (0..20).map(|index| message(&format!("m{index}"), Role::User, "text")).collect::<Vec<_>>();

    let store = store("search-around", &[("tui-main", messages)]);
    let session = &store.sessions["tui-main"];

    let shown = |id: &str| {
        let part = around(session, id).unwrap();

        (part.messages[0].id.clone(), part.messages.last().unwrap().id.clone())
    };

    assert_eq!(shown("m10"), ("m7".into(), "m13".into()));
    assert_eq!(shown("m0"), ("m0".into(), "m3".into()));
    assert_eq!(shown("m19"), ("m16".into(), "m19".into()));
    assert!(around(session, "missing").is_none());
}

#[test]
fn a_printed_command_cannot_be_extended_by_a_message_id() {
    assert_eq!(argument("tui-user-17-1"), "tui-user-17-1");
    assert_eq!(argument("x; rm -rf ~"), "'x; rm -rf ~'");
    assert_eq!(argument("a'b\u{1b}"), r"'a'\''b'");
}
