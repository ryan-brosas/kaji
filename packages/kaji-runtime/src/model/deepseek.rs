//! Pinned, non-thinking DeepSeek chat completions, direct or through Zro.
//! The journal owns reservations. The adapter never schedules another send.
mod sse;
#[cfg(test)]
mod tests;
mod zro;

use super::{Failure, Model, Request, Running, stream::Terminal};
use crate::{
    actions,
    session::{Error, Http429, Preview},
};
use futures_util::StreamExt;
use reqwest::{Client, StatusCode, Url, header};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::time::{Instant, timeout, timeout_at};
use tokio_util::sync::CancellationToken;

const ZRO_MODEL: &str = "deepseek-v4.1-flash-1214";
const WINDOW: u64 = 8192;
const OUTPUT: u64 = 1024;
const MARGIN: u64 = 256;
const INPUT: u64 = WINDOW - OUTPUT - MARGIN;
const IDLE: Duration = Duration::from_secs(30);
const DEADLINE: Duration = Duration::from_secs(120);
const UNCERTAIN: &str = "interrupted";

/// Trusted host configuration. Never accept this from a workspace or model.
/// Approval certifies the exact dated revision, non-thinking tool continuation,
/// and a conservative input bound of 6,912 tokens for every supported request
/// up to 6,912 rendered bytes, including tools. Bytes alone do not certify it.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeepSeekOptions {
    /// Native revisions end in -YYYYMMDD. Zro requires deepseek-v4.1-flash-1214.
    pub revision: String,
    /// Opaque operator account reference, never a key.
    pub account: String,
    /// Session ceiling in millionths of one US dollar.
    pub max_cost_microusd: u64,
    /// Verified upper bound at the pinned account price for 6,912 input and
    /// 1,024 output tokens. Must cover a completely cold cache.
    pub request_bound_microusd: u64,
    /// Restrict the tool surface to a single checked guest program.
    pub guest: bool,
    pub approved_non_thinking_tools: bool,
    /// Keep a clone in the host to revoke queued and in-flight requests.
    #[serde(skip)]
    pub revocation: CancellationToken,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Route {
    Native,
    Zro,
}

impl Route {
    pub(crate) fn bind(
        self,
        options: DeepSeekOptions,
        grant: Option<&crate::session::InspectorGrant>,
    ) -> Result<(Vec<u8>, Arc<dyn Model>), Error> {
        let (mut binding, mut model) = self.connect(options)?;
        model.grant = grant.cloned();
        // Pin the inspection contract separately from tool-free author drafts.
        binding.extend_from_slice(b"\0programs-v3");
        Ok((binding, Arc::new(model)))
    }

    pub(crate) fn connect(self, options: DeepSeekOptions) -> Result<(Vec<u8>, DeepSeek), Error> {
        // Each version fixes the origin, credential source and wire policy.
        // Preserve the original native binding for existing sessions.
        let mut binding = match self {
            Self::Native => b"deepseek-v1:".to_vec(),
            Self::Zro => b"zro-v2:".to_vec(),
        };
        serde_json::to_writer(&mut binding, &options).map_err(|_| Error::Denied)?;
        let mut builder = client();
        if self == Self::Zro
            && let Some(value) = std::env::var_os("KAJI_ZRO_HTTPS_PROXY")
        {
            let proxy = zro::proxy(value.to_str().ok_or(Error::Denied)?)?;
            binding.extend_from_slice(proxy.as_str().as_bytes());
            builder = builder.proxy(reqwest::Proxy::https(proxy).map_err(|_| Error::Denied)?);
        }
        Ok((binding, DeepSeek::new(self, options, builder)?))
    }

    fn credential_env(self) -> &'static str {
        match self {
            Self::Native => "KAJI_DEEPSEEK_API_KEY",
            Self::Zro => "KAJI_ZRO_API_KEY",
        }
    }
}

pub(crate) struct DeepSeek {
    route: Route,
    grant: Option<crate::session::InspectorGrant>,
    options: DeepSeekOptions,
    endpoint: Url,
    client: Client,
    last_send: AtomicU64,
}

fn pinned(revision: &str) -> bool {
    let Some((family, date)) = revision
        .strip_prefix("deepseek-")
        .and_then(|s| s.rsplit_once('-'))
    else {
        return false;
    };
    if family.is_empty()
        || family.len() > 96
        || family
            .split('-')
            .any(|s| s.is_empty() || matches!(s, "latest" | "reasoner" | "thinking"))
        || !family
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'-'))
        || date.len() != 8
        || !date.bytes().all(|b| b.is_ascii_digit())
    {
        return false;
    }
    let Ok(n) = date.parse::<u32>() else {
        return false;
    };
    let year = n / 10000;
    let month = n / 100 % 100;
    let days = match month {
        2 if year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400)) => {
            29
        }
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        _ => return false,
    };
    year >= 2023 && (1..=days).contains(&(n % 100))
}

fn retry_after(headers: &header::HeaderMap) -> Option<u64> {
    let mut values = headers.get_all(header::RETRY_AFTER).iter();
    let delay = values.next()?.to_str().ok()?.trim_matches([' ', '\t']);
    // A date requires a trusted clock. Never shorten a malformed or
    // ambiguous delay to zero, or keep an arbitrary header string.
    if values.next().is_some() || !delay.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    delay.parse().ok()
}

fn client() -> reqwest::ClientBuilder {
    Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .timeout(DEADLINE)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Projection {
    catalog_version: u8,
    tools: Vec<Value>,
    messages: Vec<Value>,
    #[serde(rename = "omitted_for_budget")]
    _omitted: usize,
}

impl DeepSeek {
    fn new(
        route: Route,
        options: DeepSeekOptions,
        builder: reqwest::ClientBuilder,
    ) -> Result<Self, Error> {
        let endpoint = match route {
            Route::Native if pinned(&options.revision) => {
                "https://api.deepseek.com/chat/completions"
            }
            Route::Zro if options.revision == ZRO_MODEL => {
                "https://zro.moonmath.ai/v1/chat/completions"
            }
            _ => return Err(Error::Denied),
        };
        if !options.approved_non_thinking_tools
            || options.account.is_empty()
            || options.account.len() > 128
            || !options
                .account
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
            || options.request_bound_microusd == 0
            || options.request_bound_microusd > options.max_cost_microusd
            || (options.guest && !cfg!(feature = "guest"))
            || options.revocation.is_cancelled()
        {
            return Err(Error::Denied);
        }
        let endpoint = Url::parse(endpoint).map_err(|_| Error::Denied)?;
        let client = builder
            .https_only(true)
            .build()
            .map_err(|_| Error::Denied)?;
        Ok(Self {
            route,
            grant: None,
            options,
            client,
            endpoint,
            last_send: AtomicU64::new(0),
        })
    }

    fn render(&self, attempt: u64, input: &[u8]) -> Result<Vec<u8>, &'static str> {
        // Attempt numbers are monotonically reserved in the session journal.
        // Never refund a previous hold from estimated or missing usage.
        if attempt == 0 || self.budget_after(attempt).is_none() {
            return Err("cost_limit");
        }
        if input.len() > INPUT as usize {
            return Err("context_limit");
        }
        let mut projection: Projection =
            serde_json::from_slice(input).map_err(|_| "invalid_projection")?;
        if !self.options.guest {
            // The direct API takes a line number. The private journal also
            // needs byte offsets for evidence revalidation. Exposing both
            // led models to pass a byte offset as the next line number.
            for message in &mut projection.messages {
                if message["role"] != "tool" {
                    continue;
                }
                let raw = message["content"].as_str().ok_or("invalid_projection")?;
                let mut page: Value =
                    serde_json::from_str(raw).map_err(|_| "invalid_projection")?;
                if let Some(items) = page["items"].as_array_mut() {
                    for span in items {
                        let fields = span.as_object_mut().ok_or("invalid_projection")?;
                        fields.remove("start");
                        fields.remove("end");
                    }
                    // A byte cursor cannot take a line override. For whole
                    // lines, expose the equivalent file-relative read using
                    // the handle issued with this page. Leave scan cursors
                    // and the journal's byte continuation untouched.
                    if let Some(text) = page["text"].as_str()
                        && page["next"].is_string()
                        && text.ends_with('\n')
                    {
                        let span = &page["items"][0];
                        let line = span["line"]
                            .as_u64()
                            .and_then(|n| n.checked_add(text.lines().count() as u64))
                            .ok_or("invalid_projection")?;
                        page["next_read"] = json!({"handle":span["handle"],"line":line,"count":actions::MAX_READ_LINES});
                        page.as_object_mut()
                            .ok_or("invalid_projection")?
                            .remove("next");
                    }
                    message["content"] = Value::String(page.to_string());
                }
            }
        }
        // Reserve an answer when no full batch plus follow-up can fit.
        // Steering can consume the entire turn without any tool history.
        // The attempt number is session-wide, so it can exceed the turn cap.
        let steered = attempt >= crate::journal::Turn::MAX_ATTEMPTS as u64
            && matches!(projection.messages.as_slice(), [system, user]
                if system["role"] == "system" && user["role"] == "user");
        if projection.tools.is_empty()
            && projection.catalog_version == actions::VERSION
            && (steered
                || projection
                    .messages
                    .last()
                    .is_some_and(|m| m["role"] == "tool"))
        {
            return self.wire(projection.messages, None);
        }
        let expected = crate::context::session_catalog(self.options.guest, self.grant.as_ref())?;
        if projection.catalog_version != actions::VERSION
            || projection.messages.is_empty()
            || projection.tools != expected.as_ref()
        {
            return Err("invalid_projection");
        }
        self.wire(projection.messages, Some(projection.tools))
    }

    #[cfg(all(feature = "fix", target_os = "linux"))]
    pub(crate) fn edit_body(&self, messages: Vec<Value>) -> Result<Vec<u8>, &'static str> {
        if self.options.guest || self.options.revocation.is_cancelled() {
            return Err("invalid_edit_profile");
        }
        self.wire(messages, None)
    }

    fn wire(
        &self,
        messages: Vec<Value>,
        tools: Option<Vec<Value>>,
    ) -> Result<Vec<u8>, &'static str> {
        let mut wire = json!({
            "model":self.options.revision,
            "max_tokens":OUTPUT,
            "stream":true,
            "messages":messages,
        });
        if let Some(tools) = tools {
            wire["tools"] = Value::Array(tools);
        }
        match self.route {
            Route::Native => wire["thinking"] = json!({"type":"disabled"}),
            Route::Zro => {
                wire["temperature"] = json!(0);
                wire["reasoning_effort"] = json!("none");
                wire["stream_options"] = json!({"include_usage":true});
            }
        }
        let bytes = serde_json::to_vec(&wire).map_err(|_| "invalid_projection")?;
        if bytes.len() > INPUT as usize {
            return Err("context_limit");
        }
        Ok(bytes)
    }

    fn inspector_revoked(&self) -> bool {
        self.grant
            .as_ref()
            .is_some_and(|grant| grant.trace().is_err())
    }

    async fn submit_prepared(
        &self,
        request: Request,
        credential: impl FnOnce() -> Option<String>,
    ) -> Result<Terminal, Failure> {
        let cancel = &self.options.revocation;
        if cancel.is_cancelled() || self.inspector_revoked() {
            return Err("binding_revoked".into());
        }
        let mut request = request;
        let body = std::mem::take(&mut request.input);
        let tools =
            serde_json::from_slice::<Value>(&body).map_err(|_| "invalid_projection")?["tools"]
                .is_array();
        let key = credential()
            .filter(|s| !s.is_empty() && s.len() <= 4096 && s.bytes().all(|b| b.is_ascii_graphic()))
            .ok_or("missing_credential")?;
        let post = self
            .client
            .post(self.endpoint.clone())
            .bearer_auth(key)
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ACCEPT, "text/event-stream");
        let post = match self.route {
            Route::Native => post,
            Route::Zro => post.header("X-Zro-Infra-Only", "true"),
        }
        .body(body)
        .build()
        .map_err(|_| "invalid_request")?;
        if cancel.is_cancelled() || self.inspector_revoked() {
            return Err("binding_revoked".into());
        }
        if self.last_send.fetch_max(request.attempt, Ordering::Relaxed) >= request.attempt {
            return Err("already_submitted".into());
        }
        // Keep the decoder outside the cancellable I/O future. A validated
        // usage frame can precede a timeout, a bad call or a missing [DONE].
        let mut decoder = sse::Decoder::new(request.attempt);
        decoder.require_model(&self.options.revision, self.route);
        let received = tokio::select! {
            biased;
            _ = cancel.cancelled() => Err(UNCERTAIN.into()),
            result = timeout(DEADLINE, self.send(post, request, &mut decoder)) => {
                result.unwrap_or(Err(UNCERTAIN.into()))
            },
        };
        let usage = decoder.usage();
        received
            .and_then(|()| self.finish(decoder, tools).map_err(Failure::from))
            .map_err(|failure| Failure { usage, ..failure })
    }

    async fn send(
        &self,
        post: reqwest::Request,
        mut request: Request,
        decoder: &mut sse::Decoder,
    ) -> Result<(), Failure> {
        let mut deadline = Instant::now() + IDLE;
        let response = timeout_at(deadline, self.client.execute(post))
            .await
            .map_err(|_| UNCERTAIN)?
            .map_err(|_| UNCERTAIN)?;
        match response.status() {
            StatusCode::OK => {}
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
                return Err("credential_rejected".into());
            }
            StatusCode::TOO_MANY_REQUESTS => {
                return Err(Failure {
                    http_429: Some(Http429::observed(
                        retry_after(response.headers()),
                        std::time::SystemTime::now(),
                    )),
                    ..Failure::from(UNCERTAIN)
                });
            }
            code if code.is_redirection() => return Err("redirect_rejected".into()),
            _ => return Err(UNCERTAIN.into()),
        }
        let content = response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.split(';').next());
        if !content.is_some_and(|s| s.trim().eq_ignore_ascii_case("text/event-stream")) {
            return Err(UNCERTAIN.into());
        }
        let mut stream = response.bytes_stream();
        let mut previews = Vec::new();
        while let Some(result) = timeout_at(deadline, stream.next())
            .await
            .map_err(|_| UNCERTAIN)?
        {
            if Instant::now() >= deadline || self.options.revocation.is_cancelled() {
                return Err(UNCERTAIN.into());
            }
            let bytes = result.map_err(|_| UNCERTAIN)?;
            let before = decoder.progress();
            // One transport read can contain both the first ID and multiple
            // text frames. Keep their previews behind the owner's commit.
            let decoded = decoder.push(&bytes, |piece| previews.push(piece.to_owned()));
            if let Some(usage) = decoder.usage() {
                let _ = request.observed_usage.set(usage);
            }
            if let Some(digest) = decoder.response_digest() {
                request.bind_response(digest).await?;
            }
            for text in previews.drain(..) {
                let _ = request.previews.send(Preview {
                    turn: request.turn,
                    attempt: request.attempt,
                    text,
                });
            }
            decoded.map_err(|_| UNCERTAIN)?;
            if decoder.progress() != before {
                deadline = Instant::now() + IDLE;
            }
        }
        Ok(())
    }

    fn finish(&self, decoder: sse::Decoder, tools: bool) -> Result<Terminal, &'static str> {
        let over_budget = decoder.exceeds_cost(self.options.request_bound_microusd);
        let terminal = decoder.finish(|name, args| {
            tools
                && self.options.guest == (name == "fabric_exec")
                && (name != "duplicates" || self.grant.is_some())
                && actions::valid(name, args)
        })?;
        // Only a complete stream can settle a reservation, even over budget.
        if over_budget {
            return Err("cost_limit");
        }
        if let Some(super::stream::TokenUsage(input, output, _)) = terminal.usage
            && (input > INPUT || output > OUTPUT)
        {
            return Err("usage_limit");
        }
        Ok(terminal)
    }
}

impl Model for DeepSeek {
    fn budget_after(&self, reservations: u64) -> Option<(u64, u64)> {
        let bound = self.options.request_bound_microusd;
        let remaining = self
            .options
            .max_cost_microusd
            .checked_sub(reservations.checked_mul(bound)?)?;
        Some((bound, remaining))
    }

    fn label(&self) -> &'static str {
        match self.route {
            Route::Native => "deepseek",
            Route::Zro => "zro",
        }
    }
    fn prepare(&self, attempt: u64, projection: Vec<u8>) -> Result<Vec<u8>, &'static str> {
        if self.options.revocation.is_cancelled() || self.inspector_revoked() {
            return Err("binding_revoked");
        }
        self.render(attempt, &projection)
    }

    fn rust_outline(&self) -> bool {
        self.route == Route::Zro
    }

    fn allows_correction(&self, _next: usize) -> bool {
        true
    }
    fn guest(&self) -> bool {
        self.options.guest
    }
    fn run(&self, request: Request) -> Running<'_> {
        Box::pin(self.submit_prepared(request, || std::env::var(self.route.credential_env()).ok()))
    }
}
