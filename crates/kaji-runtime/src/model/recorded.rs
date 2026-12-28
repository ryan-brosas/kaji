//! Replay one scripted response per complete exchange through the normal assembler.
use super::{
    Failure, Model, Request, Running,
    stream::{Assembler, Frame, TokenUsage},
};
use crate::{actions, session::Preview};
use serde_json::Value;
use std::{borrow::Cow, cell::OnceCell};

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Response {
    pub text: String,
    /// Provider call ID, action name and raw JSON arguments in wire order.
    pub calls: Vec<(String, String, String)>,
    pub usage: Option<(u64, u64)>,
    pub interrupted: bool,
}

impl Response {
    /// Normalize only a complete batch. Recorded mode selects one tool
    /// catalog for the whole recording, so a mixed batch cannot be replayed.
    pub(super) fn assembled(assembly: Assembler) -> Result<Self, &'static str> {
        let terminal = assembly.eof(actions::valid)?;
        if terminal.calls.iter().any(|call| call.name == "fabric_exec")
            && terminal.calls.iter().any(|call| call.name != "fabric_exec")
        {
            return Err("mixed_catalogs");
        }
        Ok(Self {
            text: terminal.text,
            calls: terminal
                .calls
                .into_iter()
                .map(|c| (c.wire_id, c.name, c.arguments))
                .collect(),
            usage: terminal.usage.map(TokenUsage::totals),
            interrupted: false,
        })
    }
}

pub(crate) struct Recorded(pub Vec<Response>, pub Vec<(String, usize, String)>);

// Ignore the tool catalog. Only messages can supply recorded evidence.
#[derive(serde::Deserialize)]
struct Projection {
    messages: Vec<Value>,
}

fn excerpts(input: &[u8], guest: bool) -> Option<Vec<(String, usize, String)>> {
    let Projection { messages } = serde_json::from_slice(input).ok()?;
    let offset = messages.iter().rposition(|m| m["role"] != "tool")? + 1;
    let mut pages = Vec::new();
    for message in &messages[offset..] {
        let mut page: Value = serde_json::from_str(message["content"].as_str()?).ok()?;
        if guest {
            page = page.get_mut("Ok")?.take();
        }
        match page {
            Value::Array(items) if guest => pages.extend(items),
            other => pages.push(other),
        }
    }
    pages
        .into_iter()
        .map(|value| {
            let page: actions::Page = serde_json::from_value(value).ok()?;
            let [span] = page.items.as_slice() else {
                return None;
            };
            Some((span.path.clone(), span.line, page.text?))
        })
        .collect()
}

// Only use handles visible in the most recent projected exchange. A recording
// has no access to the workspace or to results omitted from the request.
fn arguments<'a>(
    name: &str,
    raw: &'a str,
    input: &[u8],
    projection: &OnceCell<Option<Projection>>,
) -> Result<Cow<'a, str>, &'static str> {
    // Validate before parsing into Value, which would collapse duplicate fields.
    if name != "read" || !actions::valid(name, raw) {
        return Ok(Cow::Borrowed(raw));
    }
    let mut args: Value = serde_json::from_str(raw).map_err(|_| "invalid_call")?;
    let handle = args["handle"].as_str().ok_or("invalid_call")?;
    let index = if handle == "$last" {
        None
    } else if let Some(index) = handle.strip_prefix("$hit:") {
        Some(index.parse::<usize>().map_err(|_| "invalid_hit")?)
    } else {
        return Ok(Cow::Borrowed(raw));
    };
    let Projection { messages } = projection
        .get_or_init(|| serde_json::from_slice(input).ok())
        .as_ref()
        .ok_or("invalid_projection")?;
    let first = messages
        .iter()
        .rposition(|m| m["role"] != "tool")
        .map_or(0, |n| n + 1);
    let latest = &messages[first..];
    let message = match index {
        Some(i) => latest.get(i),
        None => latest.last(),
    }
    .ok_or("missing_hit")?;
    let page: Value =
        serde_json::from_str(message["content"].as_str().ok_or("invalid_projection")?)
            .map_err(|_| "invalid_projection")?;
    let hit = page["items"][0]["handle"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or("missing_hit")?;
    args["handle"] = Value::String(hit.into());
    Ok(Cow::Owned(args.to_string()))
}

impl Model for Recorded {
    fn label(&self) -> &'static str {
        "recorded"
    }
    fn allows_correction(&self, next: usize) -> bool {
        next < self.0.len()
    }
    fn guest(&self) -> bool {
        self.0
            .iter()
            .flat_map(|r| &r.calls)
            .any(|(_, name, _)| name == "fabric_exec")
    }
    fn run(&self, request: Request) -> Running<'_> {
        Box::pin(async move {
            let response = self.0.get(request.exchange).ok_or("recording_exhausted")?;
            if response.calls.is_empty()
                && !self.1.is_empty()
                && excerpts(&request.input, self.guest()).as_ref() != Some(&self.1)
            {
                return Err("fixture_mismatch".into());
            }
            let attempt = request.attempt;
            let mut stream = Assembler::new(attempt);
            for bytes in response
                .text
                .as_bytes()
                .chunks(response.text.len().div_ceil(2).max(1))
            {
                if let Some(text) = stream.push(attempt, Frame::Text(bytes))? {
                    let _ = request.previews.send(Preview {
                        turn: request.turn,
                        attempt,
                        text: text.into(),
                    });
                }
            }
            let projection = OnceCell::new();
            for (index, (id, name, raw)) in response.calls.iter().enumerate() {
                let index = u32::try_from(index).map_err(|_| "invalid_call_identity")?;
                stream.push(attempt, Frame::Start(index, id, name))?;
                let args = arguments(name, raw, &request.input, &projection)?;
                for bytes in args.as_bytes().chunks(args.len().div_ceil(2).max(1)) {
                    stream.push(attempt, Frame::Delta(index, bytes))?;
                }
                stream.push(attempt, Frame::End(index))?;
            }
            if let Some((input, output)) = response.usage {
                stream.push(attempt, Frame::Usage(TokenUsage(input, output, None)))?;
            }
            tokio::task::yield_now().await;
            let usage = stream.usage();
            let failure = |code| Failure {
                usage,
                ..Failure::from(code)
            };
            let end = if response.interrupted {
                Frame::Interrupted
            } else {
                Frame::Finish
            };
            stream.push(attempt, end).map_err(failure)?;
            stream
                .eof(|name, raw| {
                    (name == "fabric_exec") == self.guest() && actions::valid(name, raw)
                })
                .map_err(failure)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn preview_precedes_terminal_and_interrupted_calls_never_escape() {
        for interrupted in [false, true] {
            let recording = Recorded(
                vec![Response {
                    text: "a界b".into(),
                    calls: vec![("c1".into(), "grep".into(), r#"{"query":"abc"}"#.into())],
                    usage: Some((12, 5)),
                    interrupted,
                }],
                Vec::new(),
            );
            let (previews, mut reader) = tokio::sync::broadcast::channel(4);
            let mut task = recording.run(Request {
                turn: crate::session::TurnId(1),
                attempt: 7,
                prompt: "inspect".into(),
                target: "memory".into(),
                input: vec![],
                exchange: 0,
                previews,
                observed_usage: Default::default(),
                #[cfg(feature = "deepseek")]
                response_start: None,
            });
            tokio::select! {
                biased;
                _ = &mut task => panic!("terminal preceded the preview"),
                first = reader.recv() => assert_eq!(first.unwrap().text, "a"),
            }
            let tail = reader.recv().await.unwrap();
            assert_eq!(tail.attempt, 7);
            assert_eq!(tail.text, "界b");
            if interrupted {
                assert_eq!(task.await.unwrap_err().code, "interrupted");
            } else {
                let terminal = task.await.unwrap();
                assert_eq!(terminal.text, "a界b");
                assert_eq!(terminal.calls[0].arguments, r#"{"query":"abc"}"#);
                assert_eq!(terminal.usage.map(|u| u.totals()), Some((12, 5)));
            }
        }
    }

    #[test]
    fn placeholders_resolve_only_projected_hits_in_the_latest_exchange() {
        let tool = |handle: &str| json!({"role":"tool","content":json!({"items":[{"handle":handle}]}).to_string()});
        let request =
            json!({"messages":[tool("old"),{"role":"assistant"},tool("first"),tool("second")]})
                .to_string();
        let projection = OnceCell::new();
        let resolve = |handle: &str| {
            let raw = json!({"handle":handle,"count":2}).to_string();
            arguments("read", &raw, request.as_bytes(), &projection)
                .map(|s| serde_json::from_str::<Value>(&s).unwrap())
        };
        assert_eq!(
            resolve("$hit:0").unwrap(),
            json!({"handle":"first","count":2})
        );
        assert_eq!(resolve("$last").unwrap()["handle"], "second");
        assert_eq!(resolve("$hit:2"), Err("missing_hit"));
    }

    #[test]
    fn duplicate_handles_stay_malformed_for_assembly() {
        let bad = r#"{"handle":"x","handle":"$last","count":1}"#;
        assert_eq!(arguments("read", bad, b"", &OnceCell::new()).unwrap(), bad);
        assert!(!actions::valid("read", bad));
    }
}
