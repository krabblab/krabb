mod continuation;
mod frame;
mod summary;
mod timing;
pub(crate) use continuation::Key;

use std::collections::VecDeque;
use summary::summarize;

use krabb_core::{
    Content, Error, Message, Result, Role,
    context::{self, Generation, Profile},
    plugin::Process,
    types::{Capability, ContextUsage, ModelRequest, Request, Response},
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::time::{Duration, Instant};

const CACHE: usize = 16;
/// Without a context window there is no token budget, so requests keep a short history.
pub(crate) const UNBUDGETED: usize = 100;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct Record {
    model: String,
    workspace: Option<String>,
    session: String,
    through: String,
    fingerprint: Vec<u8>,
    pub summary: Message,
}

const PROFILE_TTL: Duration = Duration::from_secs(300);

pub(crate) struct Context {
    /// The messages that a conversation keeps. Shortly before its oldest ones go, they are
    /// summarized.
    pub history: usize,
    profiles: VecDeque<(String, Instant, Profile)>,
    records: VecDeque<Record>,
    continuations: continuation::Cache,
    /// What the request that was prepared last takes of its window, by estimate.
    prepared: Option<ContextUsage>,
}

impl Default for Context {
    fn default() -> Self {
        Self {
            history: crate::limits::Config::default().messages,
            profiles: VecDeque::new(),
            records: VecDeque::new(),
            continuations: continuation::Cache::default(),
            prepared: None,
        }
    }
}

impl Context {
    pub fn cached(&self, model: &str) -> Option<Profile> {
        self.profiles
            .iter()
            .find(|(name, time, _)| name == model && time.elapsed() < PROFILE_TTL)
            .map(|(_, _, profile)| profile.clone())
    }

    pub fn invalidate(&mut self) {
        self.profiles.clear();
    }

    /// The use of the request that was just prepared, for `measure` once its reply is there.
    pub fn take_prepared(&mut self) -> Option<ContextUsage> {
        self.prepared.take()
    }

    pub fn capture(&mut self, key: Option<Key>, response: &Response) {
        if let Some(key) = key {
            self.continuations.capture(key, response);
        }
    }

    pub async fn summarize(
        &mut self,
        process: &mut Process,
        input: &ModelRequest,
        id: u64,
        deadline: Instant,
    ) -> Result<String> {
        let mut profile = if process.hello.capabilities.contains(&Capability::Context) {
            self.profile(process, &input.model, id, deadline).await?
        } else {
            Profile {
                window: Some(context::Window { tokens: 16384, output: 2048 }),
                ..Profile::default()
            }
        };

        profile.settle(false);

        let window = profile.window.ok_or_else(|| {
            Error::Protocol("The provider did not supply a compaction budget.".into())
        })?;
        let target = (window.input()? / 4).clamp(1, 512).min(window.output);

        summarize(process, &profile, input, &input.messages, target, id, deadline).await
    }

    pub fn restore(&mut self, record: Record) {
        self.records.retain(|old| {
            old.model != record.model
                || old.workspace != record.workspace
                || old.session != record.session
        });

        self.records.push_back(record);

        if self.records.len() > CACHE {
            self.records.pop_front();
        }
    }

    pub fn record(&self, model: &str, workspace: Option<&str>, session: &str) -> Option<Record> {
        self.records
            .iter()
            .rev()
            .find(|record| {
                record.model == model
                    && record.workspace.as_deref() == workspace
                    && record.session == session
            })
            .cloned()
    }

    pub async fn prepare(
        &mut self,
        process: &mut Process,
        request: &mut Request,
        deadline: Instant,
    ) -> Result<()> {
        let Request::Call { id, method, params, .. } = request else {
            return Ok(());
        };

        if method != "generate" {
            return Ok(());
        }

        if !process.hello.capabilities.contains(&Capability::Context) {
            if params["generation"].get("limits").is_some_and(|value| !value.is_null()) {
                return Err(Error::Denied(
                    "The provider does not advertise inference deadlines.".into(),
                ));
            }

            if params["messages"].as_array().is_some_and(|messages| messages.len() > UNBUDGETED) {
                let mut input: ModelRequest = serde_json::from_value(params.take())?;

                recent(&mut input.messages);
                *params = serde_json::to_value(input)?;
            }

            return Ok(());
        }

        let mut input: ModelRequest = serde_json::from_value(params.take())?;
        let requested = input.generation.and_then(|generation| generation.limits);

        if let Some(limits) = requested {
            limits.validate()?;
        }

        self.continuations.restore(&mut input);
        let mut profile = self.profile(process, &input.model, *id, deadline).await?;
        let mut summarizing = profile.clone();

        // A turn whose grant forbids search says so in its generation.
        let search =
            profile.search && input.generation.is_none_or(|value| value.search && !value.summary);

        profile.settle(search);
        // Summaries never search, so a long history takes few of them.
        summarizing.settle(false);

        let limits = if profile.execution.as_ref().is_some_and(|profile| profile.deadlines) {
            let remaining = timing::remaining(deadline);

            if remaining == 0 {
                return Err(Error::Limit(krabb_core::execution::Expiry::Total.to_string()));
            }

            let default = krabb_core::execution::Limits {
                first_millis: remaining,
                idle_millis: remaining,
                total_millis: remaining,
                ceiling_millis: None,
            };

            Some(requested.unwrap_or(default).restrict(remaining)?)
        } else if requested.is_some() {
            return Err(Error::Denied(
                "The provider does not advertise inference deadlines.".into(),
            ));
        } else {
            None
        };

        let Some(window) = profile.window else {
            match &mut input.generation {
                Some(generation) => generation.limits = limits,

                None => {
                    input.generation = limits.map(|limits| Generation {
                        output: crate::inference::WINDOW_OUTPUT,
                        limits: Some(limits),
                        summary: false,
                        search: false,
                    });
                }
            }

            recent(&mut input.messages);
            timing::restrict(&mut input, deadline)?;
            *params = serde_json::to_value(input)?;
            return Ok(());
        };

        let budget = window.input()?;
        input.generation = Some(Generation {
            limits,
            output: input.generation.map_or(window.output, |value| value.output.min(window.output)),
            summary: input.generation.is_some_and(|value| value.summary),
            search,
        });

        let session =
            input.messages.last().map(|message| message.session.clone()).unwrap_or_default();
        let record = self.record(&input.model, input.workspace.as_deref(), &session);

        let crowded = input.messages.len() >= self.history.saturating_sub(10);

        if record.is_some()
            || crowded
            || context::estimate(&input.messages, &input.tools) > budget
            || !frame::fits(&input)
        {
            let source = input.messages.clone();

            if let Some(record) = record {
                record.apply(&mut input.messages)?;
            }

            if crowded
                || context::estimate(&input.messages, &input.tools) > budget
                || !frame::fits(&input)
            {
                self.compact(process, &summarizing, &mut input, &source, *id, deadline).await?;
            }
        }

        // Truncation is a last resort after the history has been summarized.
        while context::estimate(&input.messages, &input.tools) > budget || !frame::fits(&input) {
            if !truncate(&mut input.messages) {
                return Err(Error::Limit(
                    "System instructions, tools, and the current turn exceed the model's input \
                     budget, so shorten the input, disable unused tools, or increase its context."
                        .into(),
                ));
            }
        }

        timing::restrict(&mut input, deadline)?;

        let used = context::estimate(&input.messages, &input.tools);

        *params = serde_json::to_value(input)?;
        // Last, so that a request that could not be prepared leaves nothing for the next one.
        self.prepared = Some(ContextUsage { used, limit: window.tokens });
        Ok(())
    }

    pub(crate) async fn profile(
        &mut self,
        process: &mut Process,
        model: &str,
        id: u64,
        deadline: Instant,
    ) -> Result<Profile> {
        if let Some(profile) = self.cached(model) {
            return Ok(profile);
        }

        let response = process
            .call_stream_timeout_async(
                Request::call(id, "model.info", serde_json::json!({"model":model})),
                deadline.saturating_duration_since(Instant::now()),
                |_| async { Ok(()) },
            )
            .await?;
        let profile: Profile = serde_json::from_value(result(response)?)?;

        for window in [profile.window, profile.without_search].into_iter().flatten() {
            window.input()?;
        }

        if let Some(execution) = &profile.execution {
            execution.validate()?;
        }

        self.profiles.retain(|(name, _, _)| name != model);
        self.profiles.push_back((model.into(), Instant::now(), profile.clone()));

        if self.profiles.len() > CACHE {
            self.profiles.pop_front();
        }

        Ok(profile)
    }

    async fn compact(
        &mut self,
        process: &mut Process,
        profile: &Profile,
        input: &mut ModelRequest,
        source: &[Message],
        id: u64,
        deadline: Instant,
    ) -> Result<()> {
        let Some(boundary) = input.messages.iter().rposition(|message| message.role == Role::User)
        else {
            return Ok(());
        };

        let older = input.messages[..boundary]
            .iter()
            .filter(|message| message.role != Role::System)
            .cloned()
            .collect::<Vec<_>>();
        let window = profile.window.unwrap();
        let target = (window.input()? / 4).clamp(1, 512).min(window.output);
        let end = summary::prefix(&older, window.input()?, target);
        let older = &older[..end];
        let Some(last) = older.last() else {
            return Ok(());
        };

        let through = last.id.clone();
        let Some(index) = source.iter().rposition(|message| message.id == through) else {
            if older.iter().all(|message| message.sender.as_deref() == Some(SUMMARY)) {
                return Ok(());
            }

            return Err(Error::Protocol("Compaction history boundary is unavailable.".into()));
        };

        let fingerprint = fingerprint(&source[..=index])?;
        let summary = summarize(process, profile, input, older, target, id, deadline).await?;
        let session = last.session.clone();
        let summary = Message {
            id: format!("compact-{through}"),
            session: session.clone(),
            role: Role::Assistant,
            sender: Some(SUMMARY.into()),
            content: vec![Content::Text {
                text: format!("Earlier conversation summary:\n{summary}"),
            }],
        };

        let record = Record {
            model: input.model.clone(),
            workspace: input.workspace.clone(),
            session,
            through: through.clone(),
            fingerprint,
            summary: summary.clone(),
        };

        let boundary = input.messages.iter().rposition(|item| item.id == through).unwrap() + 1;
        replace(&mut input.messages, boundary, summary);
        self.restore(record);
        Ok(())
    }
}

/// Adds to RESPONSE how much of the context is in use, against the window that applied to the
/// request PREPARED.
pub(crate) fn measure(response: &mut Response, prepared: Option<ContextUsage>) {
    let (Some(prepared), Some(result)) = (prepared, response.result.as_mut()) else { return };

    let own = serde_json::from_value::<ContextUsage>(result["context_usage"].clone()).ok();

    let (used, limit) = match own {
        // The provider may know a larger window than Krabb lets it fill.
        Some(own) => (own.used, own.limit.min(prepared.limit)),

        // A provider may add up several requests, but the estimate is above any single one.
        None => {
            let input = result["input"].as_u64().map_or(prepared.used, |it| it.min(prepared.used));
            let output = result["output"].as_u64().unwrap_or(0);

            (input.saturating_add(output), prepared.limit)
        }
    };

    if result.is_object() {
        result["context_usage"] = serde_json::json!({ "used": used.min(limit), "limit": limit });
    }
}

impl Record {
    pub fn apply(&self, messages: &mut Vec<Message>) -> Result<bool> {
        let Some(index) = messages.iter().position(|message| message.id == self.through) else {
            return Ok(false);
        };

        if fingerprint(&messages[..=index])? != self.fingerprint {
            return Ok(false);
        }

        replace(messages, index + 1, self.summary.clone());
        Ok(true)
    }
}

/// The sender of compaction summaries in what the model sees.
pub(crate) const SUMMARY: &str = "compaction";

/// Keeps the latest history and what it builds on: a `/compact` summary, or else the opening
/// request a long task depends on. System messages do not count toward the limit.
fn recent(messages: &mut Vec<Message>) {
    let count = |messages: &[Message]| {
        messages.iter().filter(|message| message.role != Role::System).count()
    };

    while count(messages) > UNBUDGETED {
        let pinned = messages
            .iter()
            .position(|message| message.sender.as_deref() == Some(SUMMARY))
            .or_else(|| messages.iter().position(|message| message.role == Role::User));

        if !crate::state::remove_oldest_message_group(messages, pinned) {
            break;
        }
    }
}

fn replace(messages: &mut Vec<Message>, boundary: usize, summary: Message) {
    let mut index = 0;

    messages.retain(|message| {
        let keep = index >= boundary || message.role == Role::System;
        index += 1;
        keep
    });

    let index = messages.iter().take_while(|message| message.role == Role::System).count();

    messages.insert(index, summary);
}

fn truncate(messages: &mut Vec<Message>) -> bool {
    let summary = messages.iter().position(|item| item.sender.as_deref() == Some(SUMMARY));
    let saved = summary.map(|index| (index, messages.remove(index)));
    let removed = context::truncate(messages);

    if let Some((index, message)) = saved {
        messages.insert(index.min(messages.len()), message);
    }

    removed || context::truncate(messages)
}

struct Fingerprint(Sha256);

impl std::io::Write for Fingerprint {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.update(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn fingerprint(messages: &[Message]) -> Result<Vec<u8>> {
    let mut digest = Fingerprint(Sha256::new());

    for message in messages.iter().filter(|message| message.role != Role::System) {
        serde_json::to_writer(
            &mut digest,
            &(&message.id, &message.session, &message.role, &message.sender),
        )?;

        for content in &message.content {
            match content {
                // Summaries use image descriptions, not temporary paths or encoded pixels.
                Content::Image { alt, .. } => serde_json::to_writer(&mut digest, &("image", alt))?,

                Content::Context { .. } => {}
                content => serde_json::to_writer(&mut digest, content)?,
            }
        }
    }

    Ok(digest.0.finalize().to_vec())
}

fn result(response: krabb_core::types::Response) -> Result<serde_json::Value> {
    response.result.ok_or_else(|| {
        response.error.map_or_else(
            || Error::Protocol("The model returned no context response.".into()),
            krabb_core::failure::decode,
        )
    })
}

#[cfg(all(test, unix))]
mod tests;

#[cfg(all(test, unix))]
use summary::{BATCHES, batches, text};
