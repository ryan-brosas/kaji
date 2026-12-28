use kaji_runtime::session::{InspectorEvent, InspectorReport};

/// Render at 48x14 or larger, clamping and returning the maximum detail offset.
pub(super) fn rows(
    report: &InspectorReport,
    selected: usize,
    detail: Option<&InspectorEvent<'_>>,
    offset: usize,
    width: u16,
    height: u16,
) -> (Vec<String>, usize) {
    let columns = usize::from(width - 1);
    let height = usize::from(height);
    let mut rows = Vec::new();

    let (first_hint, second_hint, max_offset) = if let Some(event) = detail {
        rows.push(format!("Event {}", event.first));
        rows.push(String::new());
        let detail = detail_lines(event, columns);
        let visible = height - 4;
        let max_offset = detail.len().saturating_sub(visible);
        rows.extend(
            detail
                .into_iter()
                .skip(offset.min(max_offset))
                .take(visible),
        );
        (
            "Up/Down scroll  Esc back  F2 text",
            "Ctrl-C quit",
            max_offset,
        )
    } else {
        rows.push("Inspector".into());
        let suffix = if report.total == 1 { "" } else { "s" };
        let mut summary = format!("{} repeated ID{suffix}", report.total);
        if report.total == 1 && report.repeated.len() == 1 {
            summary.push_str(&format!(" - {}", report.repeated[0]));
        }
        if report.truncated {
            summary.push_str(" (truncated)");
        }
        rows.push(summary);
        rows.push(String::new());

        let visible = height - 5;
        let selected = selected.min(report.repeated.len().saturating_sub(1));
        let start = selected.saturating_add(1).saturating_sub(visible);
        if report.repeated.is_empty() {
            rows.push("No repeated IDs to open.".into());
        } else {
            rows.extend(
                report
                    .repeated
                    .iter()
                    .enumerate()
                    .skip(start)
                    .take(visible)
                    .map(|(index, first)| {
                        let marker = if index == selected { '>' } else { ' ' };
                        format!("{marker} {first}")
                    }),
            );
        }
        (
            "Up/Down select  Enter open  F2 text",
            "Esc quit  Ctrl-C quit",
            0,
        )
    };

    rows.resize(height - 2, String::new());
    rows.push(first_hint.into());
    rows.push(second_hint.into());
    (rows, max_offset)
}

fn detail_lines(event: &InspectorEvent<'_>, columns: usize) -> Vec<String> {
    let mut lines = vec![format!("Kind: {}", event.kind), "Trace:".into()];
    // Inspector traces are fixed-length ASCII hex; event kinds are allowlisted.
    for start in (0..event.trace.len()).step_by(columns) {
        lines.push(event.trace[start..event.trace.len().min(start + columns)].into());
    }
    lines.push("Observations:".into());

    let mut line = String::new();
    for (index, position) in event.observations.iter().enumerate() {
        let comma = if index + 1 < event.observations.len() {
            ","
        } else {
            ""
        };
        let item = format!("{position}{comma}");
        if !line.is_empty() && line.len() + 1 + item.len() > columns {
            lines.push(std::mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(&item);
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}
