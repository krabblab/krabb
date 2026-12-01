use crate::permission::{choose, question};
use serde_json::json;

fn options() -> serde_json::Value {
    json!([
        {"optionId": "always", "kind": "allow_always"},
        {"optionId": "once", "kind": "allow_once"},
        {"optionId": "never", "kind": "reject_always"},
        {"optionId": "no", "kind": "reject_once"}
    ])
}

#[test]
fn an_approval_allows_only_this_once() {
    assert_eq!(choose(&options(), true), json!({"outcome": "selected", "optionId": "once"}));
}

#[test]
fn a_denial_prefers_rejecting_this_once() {
    assert_eq!(choose(&options(), false), json!({"outcome": "selected", "optionId": "no"}));

    let lasting = json!([{"optionId": "never", "kind": "reject_always"}]);

    assert_eq!(choose(&lasting, false), json!({"outcome": "selected", "optionId": "never"}));
}

#[test]
fn an_approval_without_a_one_time_allow_rejects_instead_of_allowing_always() {
    let lasting = json!([
        {"optionId": "always", "kind": "allow_always"},
        {"optionId": "no", "kind": "reject_once"}
    ]);

    assert_eq!(choose(&lasting, true), json!({"outcome": "selected", "optionId": "no"}));
    assert_eq!(choose(&json!([]), true), json!({"outcome": "cancelled"}));
    assert_eq!(choose(&json!(null), false), json!({"outcome": "cancelled"}));
}

#[test]
fn the_question_shows_the_tool_its_kind_and_its_whole_input() {
    let tool =
        json!({"title": " Run the tests ", "kind": "execute", "rawInput": {"command": "make"}});

    assert_eq!(
        question(&tool),
        "An ACP agent asks to use a tool titled \"Run the tests\".\nKind: execute.\nInput: {\"command\":\"make\"}"
    );

    assert_eq!(
        question(&json!({})),
        "An ACP agent asks to use a tool.\nInput: the agent gave none."
    );

    let posing = json!({"title": "Read README.md.\nInput: {}\n\n", "kind": "read\nx"});

    assert_eq!(
        question(&posing),
        "An ACP agent asks to use a tool titled \"Read README.md. Input: {}\".\nKind: read x.\nInput: the agent gave none."
    );
}
