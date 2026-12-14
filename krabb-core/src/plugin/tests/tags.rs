use super::*;

use crate::plugin::{Line, Tag, named_call, prefixed};

tokio::task_local! {
    static LABEL: String;
}

/// Serves a plugin whose `generate` sends the diagnostic it would write as an event, then
/// waits, so the host can look up the call's tag while the call is still open.
fn plugin(concurrent: bool) -> Line {
    let (host, plugin) = duplex(64 * 1024);
    let (host_read, host_write) = split(host);
    let (plugin_read, plugin_write) = split(plugin);

    let handle = |request: Request, mut emitter: Emitter| async move {
        let Request::Call { id, .. } = request else { return Ok(None) };

        emitter.event(json!({"line": emitter.diagnostic("working")})).await?;

        tokio::time::sleep(Duration::from_millis(100)).await;

        Ok(Some(Response::ok(id, json!({}))))
    };

    if concurrent {
        tokio::spawn(serve_io_events_concurrent(
            hello(),
            BufReader::new(plugin_read),
            plugin_write,
            handle,
        ));
    } else {
        tokio::spawn(async move {
            let mut handle = handle;
            serve_io_events(hello(), BufReader::new(plugin_read), plugin_write, &mut handle).await
        });
    }

    let line = Line::start(BufReader::new(host_read), host_write, concurrent);

    line.tag_calls(Arc::new(|| LABEL.try_with(|label| Arc::new(label.clone()) as Tag).ok()));

    // Wide enough that a slow runner never ages a just-ended call out mid-test.
    line.widen(Duration::from_secs(30));

    line
}

fn label(tag: Option<Tag>) -> Option<String> {
    tag.and_then(|tag| tag.downcast_ref::<String>().cloned())
}

async fn greet(line: &Line) {
    let request =
        Request::call(1, "hello", json!({"protocol": Protocol::CURRENT, "parallel": true}));

    line.call(request, Duration::from_secs(2), |_| async { Ok(()) }, refuse, None).await.unwrap();
}

async fn refuse(request: Request) -> crate::Result<Response> {
    Err(crate::Error::Protocol(format!("unexpected host request {:?}", request.id())))
}

/// Runs `generate` as LABEL, returning the labels of the tags found for its diagnostic, first
/// by the call the line names and then by the line alone.
async fn generate(line: &Line, id: u64, name: &str) -> (Option<String>, Option<String>) {
    let found = std::sync::Mutex::new((None, None));
    let request = Request::call(id, "generate", json!({}));

    let note = |request: Request| {
        if let Request::Note { params, .. } = &request {
            let (call, _) = named_call(params["event"]["line"].as_str().unwrap());

            *found.lock().unwrap() = (label(line.tag_of(call)), label(line.tag_of(None)));
        }

        std::future::ready(Ok(()))
    };

    let call = line.call(request, Duration::from_secs(5), note, refuse, None);

    LABEL.scope(name.to_owned(), call).await.unwrap();

    found.into_inner().unwrap()
}

#[tokio::test]
async fn parallel_diagnostics_belong_to_the_call_they_name() {
    let line = plugin(true);

    greet(&line).await;

    let (first, second) = tokio::join!(generate(&line, 2, "first"), generate(&line, 3, "second"));

    assert_eq!(first.0.as_deref(), Some("first"));
    assert_eq!(second.0.as_deref(), Some("second"));

    // Two calls are open, so a line that names neither belongs to no call.

    assert_eq!((first.1, second.1), (None, None));
}

#[tokio::test]
async fn one_call_owns_the_diagnostics_written_during_it_and_just_after() {
    let line = plugin(false);

    greet(&line).await;

    let (named, unnamed) = generate(&line, 2, "only").await;

    assert_eq!(named.as_deref(), Some("only"));
    assert_eq!(unnamed.as_deref(), Some("only"));

    // Stderr is read apart from the answer, so a line arriving just after it still counts.

    assert_eq!(label(line.tag_of(None)).as_deref(), Some("only"));
}

#[tokio::test]
async fn a_line_two_calls_could_own_gets_no_tag() {
    let line = plugin(false);

    greet(&line).await;
    generate(&line, 2, "earlier").await;

    // The earlier call just ended and the later one is open, so an unnamed line is ambiguous.
    let (_, unnamed) = generate(&line, 3, "later").await;

    assert_eq!(unnamed, None);
}

#[tokio::test]
async fn untagged_lines_and_unknown_calls_get_no_tag() {
    let line = plugin(false);

    assert!(line.tag_of(None).is_none());
    assert!(line.tag_of(Some(7)).is_none());
}

#[test]
fn diagnostics_name_their_call_only_when_there_is_one() {
    assert_eq!(prefixed(Some(42), "slow reply"), "[call 42] slow reply");
    assert_eq!(prefixed(None, "slow reply"), "slow reply");

    assert_eq!(named_call("[call 42] slow reply"), (Some(42), "slow reply"));
    assert_eq!(named_call("slow reply"), (None, "slow reply"));
    assert_eq!(named_call("[call x] slow reply"), (None, "[call x] slow reply"));
    assert_eq!(named_call("[call 42]"), (None, "[call 42]"));
}

#[tokio::test]
async fn a_finished_call_stops_owning_lines_after_the_grace_period() {
    let line = plugin(false);

    line.widen(Duration::ZERO);

    greet(&line).await;
    generate(&line, 2, "done").await;

    tokio::time::sleep(Duration::from_millis(5)).await;

    assert!(line.tag_of(None).is_none());
}
