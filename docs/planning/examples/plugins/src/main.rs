//! One fixed package shape. All executable code is compiled into this host.
use serde::Deserialize;
use std::collections::BTreeSet;

const MANIFEST: &str = include_str!("../plugin.json");
const SKILL: &str = include_str!("../skills/check-replay/SKILL.md");
type Checked<T> = Result<T, &'static str>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Plugin {
    api: u32,
    id: String,
    version: String,
    tool: Tool,
    actor: Actor,
    panel: Panel,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Tool {
    id: String,
    factory: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Actor {
    id: String,
    tool: String,
    skill: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Panel {
    slot: String,
    renderer: String,
    source: String,
}

struct Catalog {
    plugin: Plugin,
    instructions: &'static str,
    generation: u64,
}
fn local_id(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_lowercase() || b == b'-')
}
fn activate(active: &mut Option<Catalog>, json: &str, skill: &'static str) -> Checked<()> {
    let p: Plugin = serde_json::from_str(json).map_err(|_| "bad manifest")?;
    if p.api != 1 || p.id != "example.replay" || p.version != "1.0.0" {
        return Err("unsupported package");
    }
    if !local_id(&p.tool.id)
        || !local_id(&p.actor.id)
        || p.actor.tool != p.tool.id
        || p.panel.source != p.tool.id
    {
        return Err("unresolved contribution");
    }
    if p.tool.factory != "trace.duplicates.v1"
        || p.panel.slot != "task.evidence"
        || p.panel.renderer != "duplicate-list.v1"
    {
        return Err("unknown factory or slot");
    }
    // Deliberately accept only the bundled header format.
    let (header, body) = skill
        .strip_prefix("---\n")
        .and_then(|s| s.split_once("\n---\n"))
        .ok_or("missing skill header")?;
    let mut lines = header.lines();
    if p.actor.skill != "check-replay"
        || lines.next() != Some("name: check-replay")
        || !lines.next().is_some_and(|s| {
            s.strip_prefix("description: ")
                .is_some_and(|d| !d.trim().is_empty())
        })
        || lines.next() != Some("disable-model-invocation: true")
        || lines.next().is_some()
        || body.trim().is_empty()
    {
        return Err("bad skill binding");
    }
    let generation = active.as_ref().map_or(1, |c| c.generation + 1);
    *active = Some(Catalog {
        plugin: p,
        instructions: body.trim(),
        generation,
    });
    Ok(())
}

struct Task<'a> {
    trace: &'a str,
    events: &'a [u64],
    read_allowed: bool,
}
struct Evidence {
    trace: String,
    ids: BTreeSet<u64>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    trace: String,
}
struct Run<'a> {
    catalog: &'a Catalog,
    goal: &'a str,
}
impl Catalog {
    fn start(&self, operator: bool) -> Checked<Run<'_>> {
        if !operator {
            return Err("operator invocation required");
        }
        Ok(Run {
            catalog: self,
            goal: self.instructions,
        })
    }
}
impl Run<'_> {
    fn call(&self, tool: &str, input: &str, task: &Task<'_>) -> Checked<Evidence> {
        if tool != self.catalog.plugin.actor.tool {
            return Err("tool unavailable");
        }
        let Input { trace } = serde_json::from_str(input).map_err(|_| "invalid input")?;
        if !task.read_allowed || trace != task.trace {
            return Err("trace denied");
        }
        if task.events.len() > 4096 {
            return Err("trace too large");
        }
        let mut seen = BTreeSet::new();
        let ids = task
            .events
            .iter()
            .copied()
            .filter(|i| !seen.insert(*i))
            .collect();
        Ok(Evidence { trace, ids })
    }
}
fn render(e: &Evidence) -> String {
    format!(
        "{} | repeated IDs ({}) | {:?}",
        e.trace.escape_default(),
        e.ids.len(),
        e.ids.iter().take(8).collect::<Vec<_>>()
    )
}

fn main() -> Checked<()> {
    let mut active = None;
    activate(&mut active, MANIFEST, SKILL)?;
    let c = active.unwrap();
    let run = c.start(true)?;
    println!(
        "{}.{} · generation {}\n{}",
        c.plugin.id, c.plugin.actor.id, c.generation, run.goal
    );
    let task = Task {
        trace: "T9",
        events: &[41, 42, 42, 43],
        read_allowed: true,
    };
    let result = run.call("duplicates", r#"{"trace":"T9"}"#, &task)?;
    println!("[{}] {}", c.plugin.panel.slot, render(&result));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> Catalog {
        let mut active = None;
        activate(&mut active, MANIFEST, SKILL).unwrap();
        active.unwrap()
    }
    #[test]
    fn broken_reload_keeps_generation() {
        let mut active = Some(fixture());
        for json in [
            MANIFEST.replace("trace.duplicates.v1", "shell"),
            MANIFEST.replace("task.evidence", "approval"),
            MANIFEST.replace("\"source\": \"duplicates\"", "\"source\": \"other\""),
            MANIFEST.replace("\"api\": 1", "\"api\": 2"),
        ] {
            assert!(activate(&mut active, &json, SKILL).is_err());
        }
        assert!(activate(&mut active, MANIFEST, "missing").is_err());
        assert_eq!(active.as_ref().unwrap().generation, 1);
        activate(&mut active, MANIFEST, SKILL).unwrap();
        assert_eq!(active.unwrap().generation, 2);
    }
    #[test]
    fn operator_only() {
        assert!(fixture().start(false).is_err())
    }
    #[test]
    fn check_grants_on_every_call() {
        let c = fixture();
        let a = c.start(true).unwrap();
        let mut task = Task {
            trace: "T9",
            events: &[3, 1, 1, 3, 3],
            read_allowed: true,
        };
        let good = r#"{"trace":"T9"}"#;
        let result = a.call("duplicates", good, &task).unwrap();
        assert_eq!(render(&result), "T9 | repeated IDs (2) | [1, 3]");
        task.read_allowed = false;
        assert!(a.call("duplicates", good, &task).is_err());
    }
    #[test]
    fn reject_override() {
        let c = fixture();
        let a = c.start(true).unwrap();
        let t = Task {
            trace: "T9",
            events: &[],
            read_allowed: true,
        };
        for request in [r#"{"trace":"T8"}"#, r#"{"trace":"T9","grant":true}"#] {
            assert!(a.call("duplicates", request, &t).is_err());
        }
        assert!(a.call("shell", r#"{"trace":"T9"}"#, &t).is_err());
    }
}
