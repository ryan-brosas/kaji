//! Run an operator-pinned standalone JavaScript CLI against a verified fix.
//! Reports are observations only. No tool output enters the decision journal.
use super::{git, runner, workflow};
use rustix::{
    fs::{CWD, Mode, OFlags, ResolveFlags, openat2},
    process::geteuid,
};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    fs::{self, File, Permissions},
    io::{Error, ErrorKind, Read, Result, Write},
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::Path,
};

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Tool {
    Fovea,
    Contour,
}

fn require(ok: bool, reason: &'static str) -> Result<()> {
    if ok {
        Ok(())
    } else {
        Err(Error::new(ErrorKind::PermissionDenied, reason))
    }
}

fn script_name(script: &Path) -> Result<&'static str> {
    match script.extension().and_then(|s| s.to_str()) {
        Some("mjs") => Ok("cli.mjs"),
        Some("cjs") => Ok("cli.cjs"),
        Some("js") => Ok("cli.js"),
        _ => Err(Error::other(
            "expected a standalone .js, .mjs or .cjs bundle",
        )),
    }
}

// Hash the same bytes we stage. Never mount an operator path or its siblings.
fn capture(node: &Path, script: &Path, tools: Option<&Path>) -> Result<String> {
    let mut hash = blake3::Hasher::new_derive_key("kaji/fix/adapter/1");
    for (source, name, limit) in [
        (node, "node", 192 << 20),
        (script, script_name(script)?, 16 << 20),
    ] {
        require(
            source.is_absolute() && source.canonicalize()?.as_os_str() == source.as_os_str(),
            "use canonical absolute tool paths",
        )?;
        let file = File::from(openat2(
            CWD,
            source,
            OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
            ResolveFlags::NO_SYMLINKS,
        )?);
        let m = file.metadata()?;
        require(
            m.is_file()
                && m.nlink() == 1
                && (1..=limit).contains(&m.len())
                && (m.uid() == 0 || m.uid() == geteuid().as_raw())
                && m.mode() & 0o022 == 0
                && (name != "node" || m.mode() & 0o111 != 0),
            "invalid adapter file, owner, permissions or size",
        )?;
        let mut out = tools
            .map(|dir| File::create_new(dir.join(name)))
            .transpose()?;
        hash.update(name.as_bytes());
        hash.update(&m.len().to_be_bytes());
        let mut reader = file.take(m.len() + 1);
        let mut buf = [0; 16384];
        loop {
            let n = reader.read(&mut buf)?;
            if n == 0 {
                break;
            }
            hash.update(&buf[..n]);
            if let Some(file) = &mut out {
                file.write_all(&buf[..n])?;
            }
        }
        require(reader.limit() == 1, "adapter changed while reading")?;
        if name == "node"
            && let Some(file) = out
        {
            file.set_permissions(Permissions::from_mode(0o500))?;
        }
    }
    Ok(hash.finalize().to_hex().to_string())
}

/// Fingerprint an independently trusted Node executable and standalone CLI.
/// Computing a pin does not run either file or attest to its provenance.
pub fn pin(node: &Path, script: &Path) -> Result<String> {
    capture(node, script, None)
}

fn contour(text: &str, mut delta: git::StagedDelta) -> Result<Value> {
    require(crate::json::bounded(text, 32, 1024), "invalid Contour JSON")?;
    let value: Value =
        serde_json::from_str(text).map_err(|_| Error::other("invalid Contour JSON"))?;
    let changed = value["changed"]
        .as_array()
        .ok_or_else(|| Error::other("missing Contour paths"))?;
    // Contour can exit successfully while omitting every unsupported path.
    require(
        value["schemaVersion"] == 1
            && value["root"] == "/work"
            && value["target"] == "staged"
            && value["baseline"] == delta.baseline
            && value.get("truncated").is_none_or(|flag| flag == false)
            && !changed.is_empty()
            && changed.len() == delta.paths.len()
            && changed
                .iter()
                .all(|item| item.as_str().is_some_and(|path| delta.paths.remove(path))),
        "expected a complete Contour report for the staged files",
    )?;
    Ok(value)
}

/// Inspect a tested candidate before acceptance. Both pins are mandatory.
pub fn inspect(
    dir: &Path,
    digest: &str,
    tool: Tool,
    node: &Path,
    script: &Path,
    expected_pin: &str,
) -> Result<Value> {
    workflow::inspect_candidate(dir, digest, |review, tree| {
        let proposal = review.proposal();
        let dir = dir.canonicalize()?;
        for path in [node, script] {
            require(
                !path.starts_with(&dir) && !path.starts_with(&proposal.source),
                "install adapter tools outside the source and session",
            )?;
        }
        let staged = runner::staging(&dir)?;
        let tools = staged.path().join("tools");
        fs::create_dir(&tools)?;
        let pin = capture(node, script, Some(&tools))?;
        require(pin == expected_pin, "adapter pin mismatch")?;
        let root = dir.join("tree");
        let work = staged.path().join("work");
        fs::create_dir(&work)?;
        git::copy_inputs(&root, &work)?;
        git::verify_copy(&root, &work, tree)?;
        let mut argv = vec![
            "/tool/node".into(),
            "--jitless".into(),
            "--max-old-space-size=96".into(),
            "--v8-pool-size=1".into(),
            format!("/tool/{}", script_name(script)?),
        ];
        let (args, delta): (&[&str], _) = match tool {
            Tool::Fovea => (&["sketch", "/work", "900"], None),
            Tool::Contour => (
                &[
                    "review",
                    "--root",
                    "/work",
                    "--json",
                    "--max-tokens",
                    "1000",
                ],
                Some(git::stage_delta(&root, &work, &proposal.base.head, tree)?),
            ),
        };
        argv.extend(args.iter().map(|s| String::from(*s)));
        let report = runner::run_adapter(&work, &tools, &argv)?;
        staged.close()?;
        require(
            report.success
                && !report.truncated
                && !report.timed_out
                && report.code == Some(0)
                && !report.stdout.trim().is_empty(),
            "adapter failed or returned incomplete output",
        )?;
        let output = match delta {
            None => Value::String(report.stdout),
            Some(delta) => contour(&report.stdout, delta)?,
        };
        Ok(json!({
            "adapter":tool, "pin":pin, "session":review.session, "revision":review.revision,
            "digest":review.digest, "base":proposal.base.head, "tree":tree, "output":output,
        }))
    })
}
