use super::*;

use crate::settings::{settings_command, setup_command};

fn report() -> serde_json::Value {
    json!({
        "text": "Settings\nModel: openai with gpt-5.",
        "steps": [
            {"name": "provider", "done": true, "text": "Provider: openai."},
            {"name": "channel", "done": false, "text": "Channel: add one.",
             "next": "krabb init channel"},
        ],
    })
}

#[tokio::test]
async fn setup_lists_each_step_with_the_command_that_completes_it() {
    let text = setup_command("home".into(), "", None, |_, method, _| async move {
        assert_eq!(method, "settings.read");

        Ok(report())
    })
    .await;

    assert_eq!(
        text,
        "✓ Provider: openai.\n○ Channel: add one.\nRun `krabb init channel` in another \
         terminal.\n> "
    );
}

#[tokio::test]
async fn settings_commands_become_requests_and_incomplete_ones_show_the_forms() {
    let cases = [
        ("access loose", json!({"setting": "access", "value": "loose"})),
        ("access loose confirm", json!({"setting": "access", "value": "loose", "confirmed": true})),
        (
            "channel telegram allow -100",
            json!({"setting": "channel", "channel": "telegram", "field": "allow",
                "value": "-100"}),
        ),
    ];

    for (command, expected) in cases {
        let (text, chosen) =
            settings_command("home".into(), "tui-main", "openai", command, |_, method, params| {
                let expected = expected.clone();

                async move {
                    assert_eq!(method, "settings.write");
                    assert_eq!(params, expected);

                    Ok(json!({"saved": true, "text": "Saved."}))
                }
            })
            .await;

        assert_eq!((text.as_str(), chosen), ("Saved.\n> ", None));
    }

    for incomplete in ["help", "model", "access loose yes", "channel telegram token x"] {
        let (text, _) =
            settings_command("home".into(), "tui-main", "openai", incomplete, |_, _, _| async {
                panic!("an incomplete command must not reach the daemon")
            })
            .await;

        assert!(text.contains("/settings channel <channel> allow <chat>"), "{text}");
    }
}

#[tokio::test]
async fn a_new_model_reaches_this_conversation_only_when_its_provider_matches() {
    for (plugin, expected) in [("openai", Some("gpt-5".to_owned())), ("codex", None)] {
        let (text, chosen) = settings_command(
            "home".into(),
            "tui-main",
            plugin,
            "model gpt-5",
            |_, method, _| async move {
                match method.as_str() {
                    "settings.write" => {
                        Ok(json!({"saved": true, "provider": "openai", "text": "Saved."}))
                    }

                    "session.model" => {
                        assert_eq!(plugin, "openai");

                        Ok(json!({}))
                    }

                    method => panic!("{method}"),
                }
            },
        )
        .await;

        assert_eq!(chosen, expected);
        assert_eq!(text.contains("This conversation now uses gpt-5."), expected.is_some());
    }
}

#[tokio::test]
async fn settings_say_what_to_do_when_the_daemon_is_stopped_or_older() {
    let older = setup_command("home".into(), "", None, |_, _, _| async {
        Err(krabb_core::Error::Denied("Method not found.".into()))
    })
    .await;

    assert!(older.contains("Update it with `krabb update`."), "{older}");

    let stopped = setup_command("home".into(), "", None, |_, _, _| async {
        Err(krabb_core::Error::Io(std::io::ErrorKind::ConnectionRefused.into()))
    })
    .await;

    assert!(stopped.contains("krabb service start"), "{stopped}");
}
