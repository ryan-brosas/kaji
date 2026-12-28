//! Fixed two-file review packages. Frontmatter never selects an executable,
//! requests file grants or triggers another skill.
use super::*;
use rustix::fs::{CWD, Dir, Mode, OFlags, ResolveFlags, openat2};
use std::{fs::File, io::Read, path::Component};

pub(super) const PROGRAM: &str = "review.kaji";

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SkillOrigin {
    pub directory: PathBuf,
    pub name: String,
    pub description: String,
    pub disable_model_invocation: bool,
    pub digest: String,
}

#[derive(Debug, Serialize)]
pub struct Skill {
    #[serde(flatten)]
    pub origin: SkillOrigin,
    pub instructions: String,
    pub program: String,
    pub fingerprint: String,
}

#[derive(Debug, Serialize)]
pub struct Preview {
    #[serde(flatten)]
    pub skill: Skill,
    pub bounds: program::Bounds,
}

/// Inspect the explicitly selected package without granting workspace access.
pub fn skill(dir: &Path) -> Result<Preview> {
    let skill = Skill::load(dir)?;
    let bounds = program::check(&skill.program).map_err(Error::other)?;
    Ok(Preview { skill, bounds })
}

// This is a small literal header grammar. Reject all ambiguous or unsupported
// syntax instead of interpreting arbitrary YAML with ad hoc substitutions.
fn parse(text: &str) -> Result<(String, String, String)> {
    let bad = || denied("invalid SKILL.md header or instructions");
    if text
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\n' | '\t' | '\r'))
    {
        return Err(bad());
    }
    // Two delimiters and three fields. Preserve the body byte for byte.
    let mut lines = text.splitn(6, '\n');
    let mut header = || -> Result<&str> {
        let line = lines.next().ok_or_else(bad)?;
        Ok(line.strip_suffix('\r').unwrap_or(line))
    };
    if header()? != "---" {
        return Err(bad());
    }
    let (mut name, mut description, mut disabled) = (None, None, false);
    for _ in 0..3 {
        let (key, value) = header()?.split_once(": ").ok_or_else(bad)?;
        match key {
            "name"
                if name.is_none()
                    && value.len() <= 64
                    && value.split('-').all(|part| {
                        !part.is_empty()
                            && part
                                .bytes()
                                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
                    }) =>
            {
                name = Some(value)
            }
            "description"
                if description.is_none()
                    && value.len() <= 256
                    && value.trim() == value
                    && value.starts_with(char::is_alphanumeric)
                    && !value.contains([':', '#', '\r', '\t']) =>
            {
                description = Some(value)
            }
            "disable-model-invocation" if !disabled && value == "true" => disabled = true,
            _ => return Err(bad()),
        }
    }
    if header()? != "---" || !disabled {
        return Err(bad());
    }
    let instructions = lines.next().ok_or_else(bad)?;
    if instructions.trim().is_empty() {
        return Err(bad());
    }
    Ok((
        name.ok_or_else(bad)?.into(),
        description.ok_or_else(bad)?.into(),
        instructions.to_owned(),
    ))
}

fn identity(file: &File) -> Result<(u64, u64, i64, i64)> {
    let m = file.metadata()?;
    Ok((m.dev(), m.ino(), m.ctime(), m.ctime_nsec()))
}

fn read(dir: &File, name: &str) -> Result<(String, String)> {
    let file = File::from(openat2(
        dir,
        name,
        OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NONBLOCK | OFlags::NOCTTY,
        Mode::empty(),
        ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS | ResolveFlags::NO_XDEV,
    )?);
    let id = identity(&file)?;
    let m = file.metadata()?;
    if !m.is_file() || m.nlink() != 1 || m.len() > 8192 {
        return Err(denied(
            "expected a single regular skill file of at most 8192 bytes",
        ));
    }
    let mut text = String::new();
    (&file).take(8193).read_to_string(&mut text)?;
    if text.len() as u64 != m.len() || identity(&file)? != id {
        return Err(denied("skill file changed while reading"));
    }
    let hash = blake3::hash(&serde_json::to_vec(&(id, &text))?);
    Ok((text, hash.to_hex().to_string()))
}

impl Skill {
    pub(super) fn load(dir: &Path) -> Result<Self> {
        if dir.components().any(|c| c == Component::ParentDir) {
            return Err(denied("use a skill directory without parent traversal"));
        }
        let open = |dir: &Path| -> Result<File> {
            Ok(File::from(openat2(
                CWD,
                dir,
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
                Mode::empty(),
                ResolveFlags::NO_SYMLINKS,
            )?))
        };
        let root = open(dir)?;
        let id = identity(&root)?;
        let directory = dir.canonicalize()?;
        for item in Dir::read_from(&root)? {
            match item?.file_name().to_bytes() {
                b"." | b".." | b"SKILL.md" | b"review.kaji" => (),
                _ => {
                    return Err(denied(
                        "a review skill contains only SKILL.md and review.kaji",
                    ));
                }
            }
        }
        let (markdown, guide) = read(&root, "SKILL.md")?;
        let (name, description, instructions) = parse(&markdown)?;
        let (program, fingerprint) = read(&root, PROGRAM)?;
        if identity(&open(&directory)?)? != id {
            return Err(denied("skill directory changed while reading"));
        }
        let mut hash = blake3::Hasher::new_derive_key("kaji/review/skill/1");
        hash.update(&serde_json::to_vec(&(&directory, id, guide, &fingerprint))?);
        Ok(Self {
            origin: SkillOrigin {
                directory,
                name,
                description,
                disable_model_invocation: true,
                digest: hash.finalize().to_hex().to_string(),
            },
            instructions,
            program,
            fingerprint,
        })
    }
}
