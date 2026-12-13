//! The stderr convention that lets a plugin serving calls in parallel name the call each
//! diagnostic belongs to: a line that starts with `[call N] `, where N is the call's ID.

const OPEN: &str = "[call ";

/// MESSAGE as one stderr line, naming CALL when there is one.
pub fn diagnostic(call: Option<u64>, message: &str) -> String {
    match call {
        Some(call) => format!("{OPEN}{call}] {message}"),
        None => message.to_owned(),
    }
}

/// The call a stderr LINE names, if any, and the line without that prefix.
pub fn named_call(line: &str) -> (Option<u64>, &str) {
    let named = line.strip_prefix(OPEN).and_then(|rest| rest.split_once("] "));

    match named.and_then(|(call, message)| Some((call.parse::<u64>().ok()?, message))) {
        Some((call, message)) => (Some(call), message),
        None => (None, line),
    }
}
