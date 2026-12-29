//! The public CLI projection is versioned independently of the journal.
use kaji_runtime::session::{
    Change, CommandId, Committed, Cursor, HistoryPage, Preview, Receipt, RequestFormat, Revision,
    SessionId, Snapshot, Status, TurnId,
};
use serde_json::{Value, json};
use std::io::{self, Write};

#[cfg(test)]
mod tests;

fn http_429(observation: &kaji_runtime::session::Http429) -> (Value, String) {
    let seconds = observation.retry_after_seconds.map(|n| n.to_string());
    let mut payload = json!({"retry_after_seconds":seconds});
    let mut line = String::from("Provider returned HTTP 429.");
    if let Some(delay) = &seconds {
        line.push_str(&format!(" Retry-After {delay} seconds."));
    }
    if let Some(deadline) = observation.not_before_unix_sec {
        payload["not_before_unix_sec"] = json!(deadline.to_string());
        line.push_str(&format!(
            " Replacement approval not before Unix second {deadline}."
        ));
    } else if observation
        .retry_after_seconds
        .is_some_and(|delay| delay > 0)
    {
        line.push_str(
            " Replacement approval blocked because the Retry-After deadline is unavailable.",
        );
    } else {
        line.push_str(" No numeric minimum for replacement approval.");
    }
    line.push_str(" No retry scheduled.");
    (payload, line)
}

pub(crate) struct Renderer<W: Write> {
    writer: W,
    json: bool,
    session: SessionId,
    in_sources: bool,
}

impl<W: Write> Renderer<W> {
    pub(crate) fn new(writer: W, json: bool, session: SessionId) -> Self {
        Self {
            writer,
            json,
            session,
            in_sources: false,
        }
    }

    // An active session must retain its bounded output wait in raw mode.
    #[cfg(all(feature = "terminal", target_os = "linux"))]
    pub(crate) fn screen(&mut self) -> io::Result<crate::screen::Screen<&mut W>> {
        crate::screen::Screen::with_output(&mut self.writer)
    }

    pub(crate) fn opened(&mut self, command: CommandId) -> io::Result<()> {
        self.write_record(
            "opened",
            None,
            None,
            json!({"command":command.to_string()}),
            &format!("Session {}  Command {command}", self.session),
        )?;
        self.flush()
    }

    pub(crate) fn receipt(&mut self, id: CommandId, receipt: Option<&Receipt>) -> io::Result<()> {
        let line = match receipt {
            Some(r) => format!(
                "Command {id} admitted at revision {}  cursor {}",
                r.revision,
                r.cursor.as_str()
            ),
            None => format!("Command {id} has no committed receipt"),
        };
        self.write_record(
            "receipt",
            receipt.and_then(|r| r.turn),
            receipt.map(|r| (r.revision, &r.cursor)),
            json!({"command":id.to_string(),"admitted":receipt.is_some()}),
            &line,
        )?;
        self.flush()
    }

    pub(crate) fn preview(&mut self, p: &Preview) -> io::Result<()> {
        self.write_record(
            "preview",
            Some(p.turn),
            None,
            json!({"attempt":p.attempt.to_string(),"text":p.text}),
            &format!("Draft {}  {}", p.attempt, p.text),
        )?;
        self.flush()
    }

    pub(crate) fn deliveries(
        &mut self,
        report: &kaji_runtime::session::DeliveryReport,
    ) -> io::Result<()> {
        // The normal record envelope would expose the session ID.
        let summary = json!({
            "v": 1, "kind": "deliveries", "deliveries": report.deliveries,
            "distinct": report.distinct, "repeated": report.repeated,
        });
        writeln!(self.writer, "{summary}")?;
        self.flush()
    }

    #[cfg(all(feature = "terminal", target_os = "linux"))]
    pub(crate) fn inspector(
        &mut self,
        report: &kaji_runtime::session::InspectorReport,
    ) -> io::Result<()> {
        if self.json {
            let summary = json!({"v": 1, "kind": "inspector", "report": report});
            writeln!(self.writer, "{summary}")?;
        } else {
            writeln!(
                self.writer,
                "Repeated IDs ({})  {:?}",
                report.total, report.repeated
            )?;
            writeln!(self.writer, "Trace {}", report.trace)?;
        }
        self.flush()
    }

    pub(crate) fn backup(&mut self, backup: &kaji_runtime::session::Backup) -> io::Result<()> {
        let summary = &backup.verified;
        self.write_record(
            "backup",
            None,
            Some((summary.revision, &summary.cursor)),
            json!({"commands":summary.commands, "events":summary.events,
                "checkpoints":summary.checkpoints, "started_unix_sec":backup.started_unix_sec,
                "digest":backup.digest}),
            "",
        )?;
        self.flush()
    }

    pub(crate) fn backup_comparison(
        &mut self,
        report: &kaji_runtime::session::BackupComparison,
    ) -> io::Result<()> {
        let saved = &report.backup;
        self.write_record(
            "backup_comparison",
            None,
            Some((report.live.revision, &report.live.cursor)),
            json!({
                "backup_revision": saved.verified.revision,
                "backup_cursor": saved.verified.cursor.as_str(),
                "started_unix_sec": saved.started_unix_sec,
                "digest": saved.digest,
                "later_revisions": report.later_revisions,
                "backup_attempt": report.outstanding.as_ref().map(|a| a.attempt),
                "live_attempt": report.live.outstanding.as_ref().map(|a| a.attempt),
            }),
            "",
        )?;
        self.flush()
    }

    pub(crate) fn verified(
        &mut self,
        summary: &kaji_runtime::session::Verification,
    ) -> io::Result<()> {
        self.write_record(
            "verified",
            None,
            Some((summary.revision, &summary.cursor)),
            json!({"commands":summary.commands,"events":summary.events,"checkpoints":summary.checkpoints}),
            &format!("Verified revision {}  Commands {}  Events {}  Checkpoints {}",
                summary.revision, summary.commands, summary.events, summary.checkpoints),
        )?;
        self.flush()
    }

    pub(crate) fn outstanding(
        &mut self,
        view: &kaji_runtime::session::AttemptView,
    ) -> io::Result<()> {
        let attempt = view.outstanding.as_ref();
        let (detail, line) = if let Some(a) = attempt {
            let status = if a.reconciliation_required {
                "Uncertain"
            } else {
                "Running"
            };
            let mut line = format!(
                "Journal state  {status}  Attempt {}  Turn {}  Reserved at revision {}",
                a.attempt, a.turn, a.reserved_at
            );
            if let Some(bytes) = a.prepared_bytes {
                line.push_str(&format!("  Prepared {bytes} input bytes"));
            }
            let usage = if let Some(u) = &a.usage {
                line.push_str(&format!(
                    "\nReported tokens  {} in, {} out",
                    u.input, u.output
                ));
                let mut counts = json!({
                    "input_tokens": u.input.to_string(),
                    "output_tokens": u.output.to_string(),
                    "cache": u.cache
                });
                if u.reviewed {
                    counts["reviewed"] = json!(true);
                    line.push_str("  Operator report");
                }
                counts
            } else {
                line.push_str("\nUsage unknown");
                Value::Null
            };
            line.push_str("\nDo not resend. Check the original attempt with the provider.");
            let mut detail = json!({
                "attempt": a.attempt.to_string(),
                "reserved_at": a.reserved_at,
                "reserved_cursor": a.reserved_cursor.as_str(),
                "prepared_bytes": a.prepared_bytes,
                "usage": usage,
                "reconciliation_required": a.reconciliation_required
            });
            if let Some(observation) = &a.http_429 {
                let (payload, message) = http_429(observation);
                detail["http_429"] = payload;
                line.push('\n');
                line.push_str(&message);
            }
            (detail, line)
        } else {
            (
                Value::Null,
                format!(
                    "No outstanding model reservation at revision {}",
                    view.revision
                ),
            )
        };
        self.write_record(
            "outstanding_attempt",
            attempt.map(|a| a.turn),
            Some((view.revision, &view.cursor)),
            json!({"outstanding":detail}),
            &line,
        )?;
        self.flush()
    }

    pub(crate) fn replacement(
        &mut self,
        review: &kaji_runtime::session::ReplacementReview,
    ) -> io::Result<()> {
        let mode = if review.guest { "guest" } else { "direct" };
        let bound = review.request_bound_microusd;
        let remaining = review.remaining_microusd;
        let available = review.remaining_attempts > 0 && remaining >= bound;
        let mut line = format!(
            "Attempt {}  revision {}  {} ({mode})\n{} turn slots left. Request bound {bound} micro-USD, session budget remaining {remaining} micro-USD.",
            review.attempt, review.revision, review.route, review.remaining_attempts
        );
        if !available {
            line.push_str("\nNo replacement fits the remaining limits.");
        }
        if bound > 0 {
            line.push_str(
                "\nThe provider may bill both attempts. Check the original before deciding.",
            );
        }
        let mut detail = json!({
            "attempt": review.attempt.to_string(), "route": review.route, "mode": mode,
            "remaining_attempts": review.remaining_attempts,
            "request_bound_microusd": bound.to_string(), "remaining_microusd": remaining.to_string(),
            "fits_budget": available, "possible_duplicate_charge": bound > 0
        });
        if let Some(observation) = &review.http_429 {
            let (payload, message) = http_429(observation);
            detail["http_429"] = payload;
            line.push('\n');
            line.push_str(&message);
        }
        self.write_record(
            "replacement_review",
            Some(review.turn),
            Some((review.revision, &review.cursor)),
            detail,
            &line,
        )?;
        self.flush()
    }

    pub(crate) fn usage(
        &mut self,
        summary: &kaji_runtime::session::UsageSummary,
    ) -> io::Result<()> {
        let first = summary.first_missing.map(|n| n.to_string());
        let outstanding = summary.outstanding.map(|n| n.to_string());
        let mut line = format!(
            "Reservations  {}  Reports  {}  Missing  {}",
            summary.reservations, summary.reports, summary.missing_reports
        );
        if let Some(n) = &first {
            line.push_str(&format!("  First missing  {n}"));
        }
        line.push_str(&format!(
            "\nReported tokens  {} in, {} out",
            summary.input_tokens, summary.output_tokens
        ));
        let cache = summary.cache;
        if cache.classified_reports == 0 {
            line.push_str("\nCache split unknown");
        } else {
            line.push_str(&format!(
                "\nCache split  {}/{} reservations  {} cached, {} uncached,",
                cache.classified_reports,
                summary.reservations,
                cache.cached_tokens,
                cache.uncached_tokens
            ));
        }
        line.push_str(&format!(
            " {} unclassified  ({} disputed reports)",
            cache.unclassified_tokens, cache.disputed_reports
        ));
        if let Some(n) = &outstanding {
            line.push_str(&format!("  Outstanding attempt  {n}"));
        }
        if summary.reconciliation_required {
            line.push_str("  Reconciliation required");
        }
        let mut detail = json!({
            "reservations": summary.reservations,
            "reports": summary.reports,
            "missing_reports": summary.missing_reports,
            "first_missing": first,
            "input_tokens": summary.input_tokens.to_string(),
            "output_tokens": summary.output_tokens.to_string(),
            "cache": cache,
            "outstanding": outstanding,
            "reconciliation_required": summary.reconciliation_required
        });
        if summary.reviewed_reports != 0 {
            line.push_str(&format!("\nOperator reports  {}", summary.reviewed_reports));
            detail["reviewed_reports"] = json!(summary.reviewed_reports);
        }
        self.write_record(
            "usage_summary",
            None,
            Some((summary.revision, &summary.cursor)),
            detail,
            &line,
        )?;
        self.flush()
    }

    pub(crate) fn queue(&mut self, queue: &kaji_runtime::session::PendingInputs) -> io::Result<()> {
        let steering: Vec<_> = queue.steering.iter().map(ToString::to_string).collect();
        let follow_ups: Vec<_> = queue.follow_ups.iter().map(ToString::to_string).collect();
        let ids = |values: &[String]| {
            if values.is_empty() {
                "none".into()
            } else {
                values.join(", ")
            }
        };
        self.write_record(
            "queue",
            None,
            Some((queue.revision, &queue.cursor)),
            json!({"steering":steering,"follow_ups":follow_ups}),
            &format!(
                "Revision {}  Steering {}  Follow-ups {}",
                queue.revision,
                ids(&steering),
                ids(&follow_ups)
            ),
        )?;
        self.flush()
    }

    pub(crate) fn recall(
        &mut self,
        page: kaji_runtime::session::RecallPage,
        continuation: Option<Option<usize>>,
    ) -> io::Result<()> {
        let hits: Vec<_> = page
            .hits
            .into_iter()
            .map(|hit| {
                json!({
                    "evidence":hit.evidence.to_string(), "path":hit.path, "revision":hit.revision,
                    "first":hit.first, "start":hit.start, "end":hit.end, "text":hit.text,
                    "truncated":hit.truncated, "complete":hit.complete, "link":hit.link,
                })
            })
            .collect();
        let mut payload = json!({"scanned":page.scanned, "hits":hits, "next":page.next});
        // Only sliced reads carry this field. Null marks their last piece.
        if let Some(offset) = continuation {
            payload["next_offset"] = json!(offset);
        }
        self.write_record("recall", None, None, payload, "")?;
        self.flush()
    }

    pub(crate) fn exchange(&mut self, turn: TurnId, index: usize, bytes: &[u8]) -> io::Result<()> {
        let messages: Value = serde_json::from_slice(bytes)?;
        self.write_record(
            "context_exchange",
            Some(turn),
            None,
            json!({"exchange":index, "bytes":bytes.len(), "messages":messages}),
            "",
        )?;
        self.flush()
    }

    pub(crate) fn request_preview(
        &mut self,
        format: RequestFormat,
        bytes: &[u8],
    ) -> io::Result<()> {
        let input: Value = serde_json::from_slice(bytes)?;
        self.write_record(
            "request_preview",
            None,
            None,
            json!({"format":format.as_str(),"bytes":bytes.len(),"input":input}),
            "",
        )?;
        self.flush()
    }

    pub(crate) fn context(
        &mut self,
        view: kaji_runtime::session::ContextProjection,
    ) -> io::Result<()> {
        let bytes = view.input.len();
        let input: Value = serde_json::from_slice(&view.input)?;
        let mut line = format!("Context  {bytes} bytes");
        let fold = if let Some(link) = view.fold {
            line.push_str(&format!(
                "  {} folded exchanges ({} calls)",
                link.exchanges, link.calls
            ));
            // The private link contains 128-bit identifiers. Keep its exact
            // JSON bytes intact through clients that parse numbers as floats.
            json!({"exchanges":link.exchanges,"calls":link.calls,"link":serde_json::to_string(&link)?})
        } else {
            Value::Null
        };
        if !self.json {
            line.push_str(&format!("  {input}"));
        }
        self.write_record(
            "context",
            None,
            None,
            json!({"bytes":bytes,"input":input,"fold":fold}),
            &line,
        )?;
        self.flush()
    }

    pub(crate) fn history(
        &mut self,
        page: &HistoryPage,
        compact: bool,
        response_digests: bool,
    ) -> io::Result<()> {
        let mut pending = page.events.as_slice();
        while let Some((first, rest)) = pending.split_first() {
            let mut count = 0;
            let (mut attempts, mut settled) = (0, 0);
            // Preserve decisions, citations, user actions and every failure.
            // A fold can cover only adjacent progress events in the same turn.
            if compact {
                for event in pending.iter().take_while(|e| e.turn == first.turn) {
                    match event.change {
                        Change::Reserved(_) => attempts += 1,
                        Change::GuestSettled { .. } => settled += 1,
                        Change::Prepared { .. } | Change::GuestComplete => {}
                        _ => break,
                    }
                    count += 1;
                }
            }
            if count < 2 {
                self.queue_history_event(first, response_digests)?;
                self.flush()?;
                pending = rest;
                continue;
            }
            let last = &pending[count - 1];
            self.write_record(
                "fold",
                first.turn,
                Some((last.revision, &last.cursor)),
                json!({"first":first.cursor.as_str(),"events":count,
                    "attempts":attempts,"guest_settled":settled}),
                &format!("{count} events  {attempts} reservations  {settled} guest results"),
            )?;
            pending = &pending[count..];
        }
        let next = page.next.as_str();
        let label = if page.more {
            "More events after"
        } else {
            "End of history at"
        };
        self.write_record(
            "page",
            None,
            None,
            json!({"more":page.more,"next":next}),
            &format!("{label} {next}"),
        )?;
        self.flush()
    }

    pub(crate) fn snapshot(&mut self, s: &Snapshot) -> io::Result<()> {
        for event in &s.recent {
            self.event(event)?;
        }
        let (status, turn) = match s.status {
            Status::Idle => ("idle", None),
            Status::Running(id) => ("running", Some(id)),
            Status::Held(id) => ("held", Some(id)),
            Status::Uncertain(id) => ("uncertain", Some(id)),
            Status::Finished(id) => ("finished", Some(id)),
            _ => return Err(io::ErrorKind::InvalidData.into()),
        };
        let target = turn.map(|id| format!("  Turn {id}")).unwrap_or_default();
        self.write_record(
            "status",
            turn,
            Some((s.revision, &s.cursor)),
            json!({"status":status}),
            &format!(
                "Session {}{target}  {status}  revision {}  cursor {}",
                self.session,
                s.revision,
                s.cursor.as_str()
            ),
        )?;
        self.flush()
    }

    pub(crate) fn event(&mut self, e: &Committed) -> io::Result<()> {
        self.queue_event(e)?;
        self.flush()
    }

    pub(crate) fn queue_event(&mut self, e: &Committed) -> io::Result<()> {
        self.queue_history_event(e, false)
    }

    fn queue_history_event(&mut self, e: &Committed, response_digests: bool) -> io::Result<()> {
        // An explicit allowlist keeps internal diagnostics and future private
        // event fields out of both output formats.
        let (kind, payload, line) = match &e.change {
            Change::Accepted(id) => (
                "accepted",
                json!({"command":id.to_string()}),
                format!("Accepted command {id}"),
            ),
            Change::Branched { from } => (
                "branched",
                json!({"from": from.as_str()}),
                format!("Branched from answer {}", from.as_str()),
            ),
            Change::Promoted(id) => (
                "promoted",
                json!({"command":id.to_string()}),
                format!("Started queued command {id}"),
            ),
            Change::Withdrawn(id) => (
                "withdrawn",
                json!({"command":id.to_string()}),
                format!("Withdrew queued command {id}"),
            ),
            Change::Steered(id) => (
                "steered",
                json!({"command":id.to_string()}),
                format!("Applied instruction {id}"),
            ),
            Change::Resumed(id) => (
                "resumed",
                json!({"command":id.to_string()}),
                format!("Resumed with command {id}"),
            ),
            Change::Reserved(attempt) => (
                "reserved",
                json!({"attempt":attempt.to_string()}),
                format!("Reserved attempt {attempt}"),
            ),
            Change::NotSent(attempt) => (
                "not_sent",
                json!({"attempt":attempt.to_string()}),
                format!("Cancelled attempt {attempt} before dispatch"),
            ),
            Change::ReplacementApproved(attempt) => (
                "replacement_approved",
                json!({"attempt":attempt.to_string()}),
                format!(
                    "Replacement approved for attempt {attempt}. Original charge still uncertain."
                ),
            ),
            Change::ResponseBound { attempt, digest } => {
                let mut payload = json!({"attempt":attempt.to_string()});
                if response_digests {
                    let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
                    payload["response_digest"] = json!(hex);
                }
                (
                    "response_bound",
                    payload,
                    format!("Provider response identified for attempt {attempt}"),
                )
            }
            Change::PreparationDiscarded => (
                "preparation_discarded",
                json!({}),
                "Rebuilding request after steering changed".into(),
            ),
            Change::Prepared { bytes, .. } => (
                "prepared",
                json!({"bytes":bytes}),
                format!("Prepared {bytes} input bytes"),
            ),
            Change::CallsAccepted { count } => (
                "calls_accepted",
                json!({"count":count}),
                format!("Tool calls accepted  {count}"),
            ),
            Change::LateUsage(report) => {
                let mut payload = json!({"attempt":report.attempt.to_string(),
                    "input":report.input,"output":report.output});
                if let Some(cache) = report.cache {
                    payload["cache"] = json!(cache);
                }
                (
                    "late_usage",
                    payload,
                    format!(
                        "Operator report for attempt {}  {} in, {} out",
                        report.attempt, report.input, report.output
                    ),
                )
            }
            Change::Usage {
                input,
                output,
                cache,
            } => {
                let mut payload = json!({"input":input,"output":output});
                if let Some(counters) = cache {
                    payload["cache"] = json!(counters);
                }
                (
                    "usage",
                    payload,
                    format!("Tokens  {input} in, {output} out"),
                )
            }
            Change::BatchRejected { count, remaining } => (
                "batch_rejected",
                json!({"count":count,"remaining":remaining}),
                format!(
                    "Rejected {count} calls before dispatch. {remaining} additional corrections available."
                ),
            ),
            Change::GuestRejected(d) => (
                "guest_rejected",
                json!(d),
                format!(
                    "Guest {} at bytes {}..{}  Expected {}. {}",
                    d.code, d.start, d.end, d.expected, d.hint
                ),
            ),
            Change::GuestWaiting { charged } => (
                "guest_waiting",
                json!({"charged":charged}),
                format!("Guest operations charged  {charged}"),
            ),
            Change::GuestSettled { ordinal } => (
                "guest_settled",
                json!({"ordinal":ordinal}),
                format!("Guest operation {ordinal} settled"),
            ),
            Change::GuestComplete => ("guest_complete", json!({}), "Guest complete".into()),
            Change::StopRequested => ("stop_requested", json!({}), "Stop requested".into()),
            Change::ToolSettled { evidence } => (
                "tool_settled",
                json!({"evidence":evidence.to_string()}),
                format!("Saved evidence [{evidence}]"),
            ),
            Change::Source {
                evidence,
                path,
                first,
                last,
                start,
                end,
                revision,
            } => (
                "source",
                json!({"evidence":evidence.to_string(),"path":path,"first":first,"last":last,"start":start,"end":end,"revision":revision}),
                format!("  [{evidence}] {path}:{first}-{last}  bytes {start}..{end}"),
            ),
            Change::Answer { text, cites } => {
                let cites: Vec<_> = cites.iter().map(ToString::to_string).collect();
                let mut line = format!("Answer  {text}");
                for id in &cites {
                    line.push_str(&format!(" [{id}]"))
                }
                ("answer", json!({"text":text,"cites":cites}), line)
            }
            Change::Failed { code } => {
                let code = public_failure(code);
                ("failed", json!({"code":code}), format!("Failed  {code}"))
            }
            Change::Stopped => (
                "stopped",
                json!({}),
                format!("Stopped  Resume with kaji resume {}", self.session),
            ),
            Change::Http429(observation) => {
                let (payload, line) = http_429(observation);
                ("http_429", payload, line)
            }
            Change::ReconciliationRequired => (
                "reconciliation_required",
                json!({}),
                "Uncertain outcome. Check the previous attempt before retrying.".into(),
            ),
            _ => return Err(io::ErrorKind::InvalidData.into()),
        };
        self.write_record(kind, e.turn, Some((e.revision, &e.cursor)), payload, &line)
    }

    fn write_record(
        &mut self,
        kind: &str,
        turn: Option<TurnId>,
        position: Option<(Revision, &Cursor)>,
        payload: Value,
        line: &str,
    ) -> io::Result<()> {
        if self.json {
            let mut record = json!({"v":1,"kind":kind,"session":self.session.to_string(),"turn":turn.map(|id|id.to_string()),"payload":payload});
            if let Some((revision, cursor)) = position {
                record["revision"] = json!(revision);
                record["cursor"] = json!(cursor.as_str());
            }
            writeln!(self.writer, "{}", safe_line(&record.to_string(), true))?;
        } else {
            if kind == "source" && !self.in_sources {
                writeln!(self.writer, "Sources")?;
            }
            self.in_sources = kind == "source";
            writeln!(self.writer, "{}", safe_line(line, false))?;
        }
        Ok(())
    }

    pub(crate) fn flush(&mut self) -> io::Result<()> {
        self.writer.flush()
    }
}

pub(crate) fn unsafe_terminal_char(c: char) -> bool {
    c.is_control()
        || matches!(c,'\u{061c}'|'\u{200e}'|'\u{200f}'|'\u{2028}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
}

// Avoid untrusted terminal escapes, line injection and bidi overrides. JSON
// already quotes C0 controls, but leaves C1 and Unicode format controls raw.
fn safe_line(line: &str, json: bool) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(line.len());
    for c in line.chars() {
        if unsafe_terminal_char(c) {
            if json {
                write!(out, "\\u{:04x}", c as u32).expect("writing to String");
            } else {
                out.extend(c.escape_default());
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn public_failure(code: &str) -> &str {
    match code {
        "context_limit"
        | "cost_limit"
        | "usage_limit"
        | "inconsistent_usage"
        | "invalid_projection"
        | "missing_credential"
        | "credential_rejected"
        | "redirect_rejected"
        | "binding_revoked"
        | "already_submitted"
        | "invalid_request"
        | "attempt_limit"
        | "steering_changed"
        | "operation_limit"
        | "invalid_call"
        | "invalid_exchange"
        | "invalid_evidence"
        | "evidence_revoked"
        | "guest_evidence_revoked"
        | "guest_intent_mismatch"
        | "guest_ledger_mismatch"
        | "guest_budget"
        | "invalid_frame"
        | "stale_frame"
        | "invalid_program"
        | "missing_guest_image"
        | "guest_source_mismatch"
        | "invalid_image"
        | "invalid_guest_output"
        | "invalid_usage"
        | "length_stop"
        | "refusal"
        | "empty_terminal"
        | "missing_terminal"
        | "incomplete_call"
        | "workspace_Denied"
        | "workspace_Stale"
        | "workspace_Limit"
        | "workspace_Cancelled"
        | "workspace_Unsupported"
        | "workspace_unavailable"
        | "fixture_mismatch"
        | "recording_exhausted"
        | "model_task_lost" => code,
        _ => "runtime_failure",
    }
}
