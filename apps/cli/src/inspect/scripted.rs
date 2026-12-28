//! Synthetic responses for the pinned A1 repository only. The runtime still
//! resolves handles, dispatches each operation and records its actual evidence.
use kaji_runtime::session::{ModelProfile, Response};
use serde_json::json;

const BRANCH: (&str, usize) = ("_ => {", 4);
const EXTRA: (&str, usize) = ("fn rejects_extra_arguments", 3);
const INVALID: (&str, usize) = ("fn rejects_invalid_program", 5);

fn batch(calls: Vec<(String, String, String)>) -> Response {
    Response {
        text: String::new(),
        calls,
        usage: Some((80, 12)),
        interrupted: false,
    }
}

fn direct(reads: &[(&str, usize)]) -> Vec<Response> {
    let mut searches = Vec::new();
    let mut pages = Vec::new();
    for (i, (query, count)) in reads.iter().enumerate() {
        searches.push((
            format!("grep-{i}"),
            "grep".into(),
            json!({"query":query}).to_string(),
        ));
        pages.push((
            format!("read-{i}"),
            "read".into(),
            json!({"handle":format!("$hit:{i}"),"count":count}).to_string(),
        ));
    }
    vec![batch(searches), batch(pages)]
}

fn program(reads: &[(&str, usize)]) -> Option<Response> {
    let source = match reads {
        [(query, count)] => format!(
            r#"{{
            let hit = kaji.grep({query:?}).await?;
            Ok(kaji.read(hit, {count}).await?)
        }}"#
        ),
        [(a, left), (b, right)] => format!(
            r#"{{
            let first = kaji.grep({a:?}).await?;
            let second = kaji.grep({b:?}).await?;
            let mut pages = kaji.collector(2)?;
            for lane in kaji.join2(kaji.read(first, {left}), kaji.read(second, {right})).await? {{
                match lane {{
                    Ok(page) => pages.push(page)?,
                    Err(error) => return Err(error),
                }}
            }}
            Ok(pages)
        }}"#
        ),
        _ => return None,
    };
    Some(batch(vec![(
        "block".into(),
        "fabric_exec".into(),
        json!({"source":source}).to_string(),
    )]))
}

pub(super) fn recording(case: &str, guest: bool) -> Option<ModelProfile> {
    let (reads, answer): (&[(&str, usize)], _) = match case {
        "Where does this CLI reject extra arguments, and which test covers it?" => (
            &[BRANCH, EXTRA],
            "The wildcard arm in main rejects extra arguments with exit code 2. The rejects_extra_arguments test checks that code for --help extra.",
        ),
        "Does rejects_extra_arguments check stderr or only the exit code?" => (
            &[EXTRA],
            "rejects_extra_arguments checks only exit code 2 for --help extra. It makes no assertion about stderr.",
        ),
        "Which test checks invalid input?" => (
            &[EXTRA, INVALID],
            "It depends on the input. rejects_extra_arguments checks exit code 2 for extra CLI arguments. rejects_invalid_program checks exit code 1 and empty stdout for a bad replay program.",
        ),
        "Simulate a lost response." => {
            // Even complete arguments cannot authorize a call without Finish.
            let mut lost = if guest {
                program(&[EXTRA])?
            } else {
                direct(&[EXTRA]).into_iter().next()?
            };
            lost.usage = None;
            lost.interrupted = true;
            return Some(ModelProfile::Recorded(vec![lost]));
        }
        _ => return None,
    };
    let mut responses = if guest {
        vec![program(reads)?]
    } else {
        direct(reads)
    };
    responses.push(Response {
        text: answer.into(),
        ..batch(vec![])
    });
    let excerpts = reads
        .iter()
        .map(|&(query, count)| {
            let (path, source, first) = if query == BRANCH.0 {
                (
                    "src/main.rs",
                    include_str!("../../../../tests/fixtures/inspect/repo/src/main.rs"),
                    84,
                )
            } else {
                (
                    "tests/cli.rs",
                    include_str!("../../../../tests/fixtures/inspect/repo/tests/cli.rs"),
                    if query == EXTRA.0 { 28 } else { 40 },
                )
            };
            (
                path.into(),
                first,
                source
                    .split_inclusive('\n')
                    .skip(first - 1)
                    .take(count)
                    .collect(),
            )
        })
        .collect();
    Some(ModelProfile::Fixture {
        responses,
        excerpts,
    })
}
