//! The phrases and timing shown while a reply is generated, and its interruption.

use super::*;

pub(super) const GENERATION_MESSAGES: &[&str] = &[
    "The Krabb is consulting the tide charts...",
    "The Krabb is pinching the problem from both sides...",
    "The Krabb is rearranging its tiny thoughts...",
    "The Krabb is checking its shell for inspiration...",
    "The Krabb is scuttling toward an answer...",
    "The Krabb is asking the sea what it thinks...",
    "The Krabb is weighing the evidence...",
    "The Krabb is tracing the thread...",
    "The Krabb is lining up the possibilities...",
    "The Krabb is turning the question over...",
    "The Krabb is checking each assumption...",
    "The Krabb is sorting signal from noise...",
    "The Krabb is mapping the way forward...",
    "The Krabb is testing a few ideas...",
    "The Krabb is untangling the tricky part...",
    "The Krabb is taking a closer look...",
    "The Krabb is connecting the scattered clues...",
    "The Krabb is comparing possible answers...",
    "The Krabb is giving the details another pass...",
    "The Krabb is following the logic through...",
    "The Krabb is thinking through the edge cases...",
    "The Krabb is finding the shape of the answer...",
    "The Krabb is checking that the pieces fit...",
    "The Krabb is narrowing things down...",
    "The Krabb is preparing a thoughtful reply...",
];

pub(super) const COMPACTION_MESSAGES: &[&str] = &[
    "The Krabb is tidying up the conversation...",
    "The Krabb is folding the earlier turns into a summary...",
    "The Krabb is packing away the older messages...",
    "The Krabb is keeping the useful bits close...",
    "The Krabb is making room for what comes next...",
];

pub(super) fn random_generation_message() -> &'static str {
    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.subsec_nanos() as usize);

    GENERATION_MESSAGES[seed % GENERATION_MESSAGES.len()]
}

pub(super) fn random_compaction_message(previous: &str) -> &'static str {
    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.subsec_nanos() as usize);

    let mut index = seed % COMPACTION_MESSAGES.len();

    if COMPACTION_MESSAGES[index] == previous {
        index = (index + 1) % COMPACTION_MESSAGES.len();
    }

    COMPACTION_MESSAGES[index]
}

pub(super) fn format_elapsed(elapsed: Duration) -> String {
    let seconds = elapsed.as_secs();

    if seconds < 60 {
        format!("{seconds}s")
    } else {
        format!("{}m {:02}s", seconds / 60, seconds % 60)
    }
}

pub(super) async fn send_command<W>(command_tx: &mut W, encoded: &str) -> std::io::Result<()>
where
    W: AsyncWrite + Unpin,
{
    command_tx.write_all(encoded.as_bytes()).await?;
    command_tx.write_all(b"\n").await
}

pub(super) fn is_escape(event: &Event) -> bool {
    matches!(event, Event::Key(key) if key.kind == KeyEventKind::Press && key.code == KeyCode::Esc)
}

pub(super) fn interrupt_generation(
    event: &Event,
    app: &mut App,
    interrupt_tx: &mpsc::UnboundedSender<()>,
) -> bool {
    if !is_escape(event) || !app.generation_active {
        return false;
    }

    if !app.interrupt_requested {
        let _ = interrupt_tx.send(());

        app.interrupt_requested = true;
        app.status = "Interrupting generation".into();
    }

    true
}
