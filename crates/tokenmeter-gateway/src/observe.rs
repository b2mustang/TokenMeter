//! Usage counters from a copy of a runtime's response. Text is parsed past, one
//! bounded message at a time, and dropped with the message.
use std::borrow::Cow;
use std::mem::take;

use serde::Deserialize;
use serde::de::IgnoredAny;
use tokenmeter_core::storage::Provider;
use tokenmeter_core::usage::{
    RegistryLabel, ReportedUsage, UsageDurations, UsageSemantics, normalize,
};
use tokenmeter_core::usage_store::Outcome;

/// Limit for one JSON document, one streamed line or one server-sent event.
const MAX_MESSAGE_BYTES: usize = 8 << 20;
const MAX_MODEL_BYTES: usize = 200;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Protocol {
    /// Ollama `/api/chat` and `/api/generate`.
    Ollama,
    /// LM Studio `/api/v1/chat`.
    LmStudio,
    /// OpenAI-compatible chat and text completions.
    Completions,
    /// OpenAI-compatible Responses.
    Responses,
    /// Anthropic-compatible Messages.
    Messages,
}

impl Protocol {
    pub(crate) fn for_path(provider: Provider, path: &str) -> Option<Self> {
        match (provider, path) {
            (Provider::Ollama, "/api/chat" | "/api/generate") => Some(Self::Ollama),
            (Provider::LmStudio, "/api/v1/chat") => Some(Self::LmStudio),
            (Provider::LmStudio, "/api/v0/chat/completions" | "/api/v0/completions")
            | (_, "/v1/chat/completions" | "/v1/completions") => Some(Self::Completions),
            (_, "/v1/responses") => Some(Self::Responses),
            (_, "/v1/messages") => Some(Self::Messages),
            _ => None,
        }
    }
}

pub(crate) fn semantics(provider: Provider) -> UsageSemantics {
    match provider {
        Provider::Ollama => UsageSemantics::OllamaV1,
        Provider::LmStudio => UsageSemantics::LmStudioV1,
        Provider::ClaudeCode | Provider::Codex => UsageSemantics::Unknown,
    }
}

/// The model a runtime named in its response.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ModelName {
    pub name: RegistryLabel,
    pub revision: Option<RegistryLabel>,
}

impl ModelName {
    fn parse(provider: Provider, value: &str) -> Option<Self> {
        // Ollama documents `model:tag`, with `latest` as the default tag.
        let (name, revision) = match provider {
            Provider::Ollama => {
                let (name, tag) = value.split_once(':').unwrap_or((value, "latest"));
                (name, Some(RegistryLabel::new(tag).ok()?))
            }
            _ => (value, None),
        };
        Some(Self {
            name: RegistryLabel::model(name).ok()?,
            revision,
        })
    }
}

#[derive(Deserialize)]
struct OllamaMessage<'a> {
    #[serde(borrow)]
    model: Option<Cow<'a, str>>,
    #[serde(default)]
    done: bool,
    #[serde(borrow)]
    done_reason: Option<Cow<'a, str>>,
    error: Option<IgnoredAny>,
    prompt_eval_count: Option<i64>,
    prompt_eval_cached_count: Option<i64>,
    eval_count: Option<i64>,
    total_duration: Option<i64>,
    load_duration: Option<i64>,
    prompt_eval_duration: Option<i64>,
    eval_duration: Option<i64>,
}

#[derive(Deserialize)]
struct Completion<'a> {
    #[serde(borrow)]
    model: Option<Cow<'a, str>>,
    usage: Option<CompletionUsage>,
    error: Option<IgnoredAny>,
}

#[derive(Deserialize)]
struct CompletionUsage {
    prompt_tokens: Option<i64>,
    completion_tokens: Option<i64>,
    total_tokens: Option<i64>,
    prompt_tokens_details: Option<InputDetails>,
    completion_tokens_details: Option<OutputDetails>,
}

#[derive(Deserialize)]
struct InputDetails {
    cached_tokens: Option<i64>,
}

#[derive(Deserialize)]
struct OutputDetails {
    reasoning_tokens: Option<i64>,
}

#[derive(Deserialize)]
struct ResponseEvent<'a> {
    #[serde(rename = "type", borrow)]
    kind: Cow<'a, str>,
    #[serde(borrow)]
    response: Option<ResponseObject<'a>>,
}

#[derive(Deserialize)]
struct ResponseObject<'a> {
    #[serde(borrow)]
    model: Option<Cow<'a, str>>,
    #[serde(borrow)]
    status: Option<Cow<'a, str>>,
    usage: Option<ResponseUsage>,
    error: Option<IgnoredAny>,
}

#[derive(Deserialize)]
struct ResponseUsage {
    input_tokens: Option<i64>,
    output_tokens: Option<i64>,
    total_tokens: Option<i64>,
    input_tokens_details: Option<InputDetails>,
    output_tokens_details: Option<OutputDetails>,
}

#[derive(Deserialize)]
struct MessageEvent<'a> {
    #[serde(rename = "type", borrow)]
    kind: Cow<'a, str>,
    #[serde(borrow)]
    message: Option<MessageStart<'a>>,
    // A complete, non-streamed message carries these two at the top level.
    #[serde(borrow)]
    model: Option<Cow<'a, str>>,
    usage: Option<MessageUsage>,
}

#[derive(Deserialize)]
struct MessageStart<'a> {
    #[serde(borrow)]
    model: Option<Cow<'a, str>>,
    usage: Option<MessageUsage>,
}

#[derive(Deserialize)]
struct MessageUsage {
    input_tokens: Option<i64>,
    output_tokens: Option<i64>,
    cache_read_input_tokens: Option<i64>,
    cache_creation_input_tokens: Option<i64>,
}

impl MessageUsage {
    /// Neither runtime documents whether its input count includes cached tokens
    /// here, so a nonzero cache count leaves the input unknown.
    fn input(&self) -> Option<i64> {
        let cached = [
            self.cache_read_input_tokens,
            self.cache_creation_input_tokens,
        ];
        self.input_tokens
            .filter(|_| cached.iter().flatten().all(|&n| n == 0))
    }
}

#[derive(Deserialize)]
struct LmStudioEvent<'a> {
    #[serde(rename = "type", borrow)]
    kind: Cow<'a, str>,
    #[serde(borrow)]
    model_instance_id: Option<Cow<'a, str>>,
    #[serde(borrow)]
    result: Option<LmStudioChat<'a>>,
}

#[derive(Deserialize)]
struct LmStudioChat<'a> {
    #[serde(borrow)]
    model_instance_id: Option<Cow<'a, str>>,
    stats: Option<LmStudioStats>,
}

#[derive(Deserialize)]
struct LmStudioStats {
    input_tokens: Option<i64>,
    total_output_tokens: Option<i64>,
    reasoning_output_tokens: Option<i64>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Framing {
    Document,
    Lines,
    Events,
}

/// How the response body stopped.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum End {
    /// The runtime finished sending.
    Eof,
    /// The client went away, or the gateway stopped.
    Dropped,
    /// The connection to the runtime failed.
    Error,
}

#[derive(Debug)]
pub(crate) struct Reading {
    pub model: Option<ModelName>,
    pub reported: ReportedUsage,
    pub durations: UsageDurations,
    pub outcome: Outcome,
}

pub(crate) struct Observer {
    provider: Provider,
    protocol: Protocol,
    /// None until a readable response starts.
    framing: Option<Framing>,
    buffer: Vec<u8>,
    /// Data lines of the current server-sent event.
    event: Vec<u8>,
    /// The current line, event or document exceeded its limit.
    skip_line: bool,
    skip_event: bool,
    model: Option<String>,
    prompt_tokens: Option<i64>,
    reported: ReportedUsage,
    durations: UsageDurations,
    finished: bool,
    failed: bool,
    no_inference: bool,
}

impl Observer {
    pub(crate) fn new(provider: Provider, protocol: Protocol) -> Self {
        Self {
            provider,
            protocol,
            framing: None,
            buffer: Vec::new(),
            event: Vec::new(),
            skip_line: false,
            skip_event: false,
            model: None,
            prompt_tokens: None,
            reported: ReportedUsage::default(),
            durations: UsageDurations::default(),
            finished: false,
            failed: false,
            no_inference: false,
        }
    }

    /// An unrecognized or compressed body stays unread, and its usage unknown.
    pub(crate) fn begin(&mut self, content_type: Option<&str>, encoded: bool) {
        let media = content_type
            .and_then(|value| value.split(';').next())
            .map(|value| value.trim().to_ascii_lowercase());
        self.framing = match media.as_deref() {
            _ if encoded => None,
            Some("application/json") => Some(Framing::Document),
            Some("application/x-ndjson") => Some(Framing::Lines),
            Some("text/event-stream") => Some(Framing::Events),
            _ => None,
        };
    }

    pub(crate) fn push(&mut self, bytes: &[u8]) {
        match self.framing {
            None => {}
            Some(Framing::Document) => self.append(bytes),
            Some(framing) => {
                for part in bytes.split_inclusive(|&b| b == b'\n') {
                    self.append(part);
                    if part.last() == Some(&b'\n') {
                        self.end_line(framing);
                    }
                }
            }
        }
    }

    fn append(&mut self, bytes: &[u8]) {
        if self.skip_line {
            return;
        }
        if self.buffer.len() + bytes.len() > MAX_MESSAGE_BYTES {
            self.buffer = Vec::new();
            self.skip_line = true;
        } else {
            self.buffer.extend_from_slice(bytes);
        }
    }

    fn end_line(&mut self, framing: Framing) {
        let mut line = take(&mut self.buffer);
        let skipped = take(&mut self.skip_line);
        while matches!(line.last(), Some(b'\n' | b'\r')) {
            line.pop();
        }
        if framing == Framing::Lines {
            if !skipped && !line.is_empty() {
                self.message(&line, false);
            }
        } else if skipped {
            self.skip_event = true;
        } else if line.is_empty() {
            let event = take(&mut self.event);
            if !take(&mut self.skip_event) && !event.is_empty() {
                self.message(&event, false);
            }
        } else if let Some(data) = line.strip_prefix(b"data:") {
            let data = data.strip_prefix(b" ").unwrap_or(data);
            if self.event.len() + data.len() > MAX_MESSAGE_BYTES {
                self.event = Vec::new();
                self.skip_event = true;
            } else if !self.skip_event {
                if !self.event.is_empty() {
                    self.event.push(b'\n');
                }
                self.event.extend_from_slice(data);
            }
        }
        // Reuse the allocation for the next line.
        line.clear();
        self.buffer = line;
    }

    /// Read one message. Anything malformed is ignored: without a readable final
    /// message the request stays unfinished and its counters unknown.
    fn message(&mut self, data: &[u8], document: bool) {
        let _ = match self.protocol {
            Protocol::Ollama => self.ollama(data),
            Protocol::LmStudio => self.lm_studio(data, document),
            Protocol::Completions => self.completions(data, document),
            Protocol::Responses => self.responses(data, document),
            Protocol::Messages => self.messages(data, document),
        };
    }

    fn name(&mut self, model: Option<Cow<'_, str>>) {
        if let Some(model) = model.filter(|m| !m.is_empty() && m.len() <= MAX_MODEL_BYTES) {
            self.model = Some(model.into_owned());
        }
    }

    fn ollama(&mut self, data: &[u8]) -> Result<(), serde_json::Error> {
        let m: OllamaMessage<'_> = serde_json::from_slice(data)?;
        self.name(m.model);
        self.failed |= m.error.is_some();
        if m.done {
            self.finished = true;
            // Loading or unloading a model answers without evaluating anything.
            self.no_inference = matches!(m.done_reason.as_deref(), Some("load" | "unload"));
            self.reported = ReportedUsage {
                input: m.prompt_eval_count,
                cache_read: m.prompt_eval_cached_count,
                output: m.eval_count,
                ..Default::default()
            };
            self.durations = UsageDurations {
                total_duration_ns: m.total_duration,
                load_duration_ns: m.load_duration,
                prompt_eval_duration_ns: m.prompt_eval_duration,
                output_eval_duration_ns: m.eval_duration,
            };
        }
        Ok(())
    }

    fn lm_studio(&mut self, data: &[u8], document: bool) -> Result<(), serde_json::Error> {
        let chat = if document {
            serde_json::from_slice::<LmStudioChat<'_>>(data)?
        } else {
            let event: LmStudioEvent<'_> = serde_json::from_slice(data)?;
            self.name(event.model_instance_id);
            // The final event still follows an error, with whatever was generated.
            self.failed |= event.kind == "error";
            match event.result {
                Some(result) if event.kind == "chat.end" => result,
                _ => return Ok(()),
            }
        };
        self.name(chat.model_instance_id);
        self.finished = true;
        if let Some(stats) = chat.stats {
            self.reported = ReportedUsage {
                input: stats.input_tokens,
                output: stats.total_output_tokens,
                reasoning: stats.reasoning_output_tokens,
                ..Default::default()
            };
        }
        Ok(())
    }

    fn completions(&mut self, data: &[u8], document: bool) -> Result<(), serde_json::Error> {
        if !document && data == b"[DONE]" {
            self.finished = true;
            return Ok(());
        }
        let m: Completion<'_> = serde_json::from_slice(data)?;
        self.name(m.model);
        self.failed |= m.error.is_some();
        self.finished |= document;
        if let Some(usage) = m.usage {
            self.reported = ReportedUsage {
                input: usage.prompt_tokens,
                output: usage.completion_tokens,
                total: usage.total_tokens,
                cache_read: usage.prompt_tokens_details.and_then(|d| d.cached_tokens),
                reasoning: usage
                    .completion_tokens_details
                    .and_then(|d| d.reasoning_tokens),
                ..Default::default()
            };
        }
        Ok(())
    }

    fn responses(&mut self, data: &[u8], document: bool) -> Result<(), serde_json::Error> {
        let object = if document {
            serde_json::from_slice::<ResponseObject<'_>>(data)?
        } else {
            let event: ResponseEvent<'_> = serde_json::from_slice(data)?;
            let last = matches!(
                &*event.kind,
                "response.completed" | "response.incomplete" | "response.failed"
            );
            self.failed |= event.kind == "error" || event.kind == "response.failed";
            match event.response {
                Some(response) if last => response,
                Some(response) => {
                    self.name(response.model);
                    return Ok(());
                }
                None => return Ok(()),
            }
        };
        self.name(object.model);
        self.failed |= object.error.is_some();
        // A response cut short by its token limit still reports final counters.
        self.finished = !matches!(object.status.as_deref(), Some("queued" | "in_progress"));
        if let Some(usage) = object.usage {
            self.reported = ReportedUsage {
                input: usage.input_tokens,
                output: usage.output_tokens,
                total: usage.total_tokens,
                cache_read: usage.input_tokens_details.and_then(|d| d.cached_tokens),
                reasoning: usage.output_tokens_details.and_then(|d| d.reasoning_tokens),
                ..Default::default()
            };
        }
        Ok(())
    }

    fn messages(&mut self, data: &[u8], document: bool) -> Result<(), serde_json::Error> {
        let event: MessageEvent<'_> = serde_json::from_slice(data)?;
        match &*event.kind {
            "error" => self.failed = true,
            "message" if document => {
                self.name(event.model);
                self.finished = true;
                if let Some(usage) = event.usage {
                    self.reported.input = usage.input();
                    self.reported.output = usage.output_tokens;
                }
            }
            // The opening counts are provisional. A zero input is a placeholder.
            "message_start" => {
                if let Some(start) = event.message {
                    self.name(start.model);
                    self.prompt_tokens = start
                        .usage
                        .and_then(|usage| usage.input())
                        .filter(|&n| n > 0);
                }
            }
            "message_delta" => {
                if let Some(usage) = event.usage {
                    self.reported.output = usage.output_tokens;
                    self.reported.input = if usage.input_tokens.is_some() {
                        usage.input()
                    } else {
                        self.prompt_tokens
                    };
                }
            }
            "message_stop" => self.finished = true,
            _ => {}
        }
        Ok(())
    }

    /// The runtime answered with a server error instead of a response.
    pub(crate) fn fail(&mut self) {
        self.failed = true;
    }

    /// None when the request evaluated nothing.
    pub(crate) fn finish(mut self, end: End) -> Option<Reading> {
        if end == End::Eof && !self.skip_line && !self.buffer.is_empty() {
            let rest = take(&mut self.buffer);
            match self.framing {
                Some(Framing::Document) => self.message(&rest, true),
                Some(Framing::Lines) => self.message(&rest, false),
                _ => {}
            }
        }
        if self.no_inference && !self.failed {
            return None;
        }
        let outcome = if self.failed {
            Outcome::Failed
        } else if self.finished {
            Outcome::Complete
        } else {
            match end {
                End::Eof => Outcome::Partial,
                End::Dropped => Outcome::Canceled,
                End::Error => Outcome::Failed,
            }
        };
        // Counters seen before the final message are not known to be final.
        // Impossible ones are as good as missing.
        let valid = self.finished
            && normalize(semantics(self.provider), self.reported).is_ok()
            && self.durations.validate().is_ok();
        Some(Reading {
            model: self
                .model
                .and_then(|name| ModelName::parse(self.provider, &name)),
            reported: if valid {
                self.reported
            } else {
                Default::default()
            },
            durations: if valid {
                self.durations
            } else {
                Default::default()
            },
            outcome,
        })
    }
}

#[cfg(test)]
mod tests;
