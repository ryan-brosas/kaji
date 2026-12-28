//! The only paths allowed in a managed project. Keep loading and staging
//! symmetric, including direct config files and clients with a config directory.
use super::super::render::{self, Project, Skill};
use super::{
    Dialect, only,
    storage::{create, directory, names, read, write},
};
use std::fs::File;

pub(super) struct Loaded {
    pub project: Project,
    pub config_id: [u64; 7],
    pub skill_id: Option<[u64; 7]>,
}

pub(super) fn load(slot: &File, dialect: Dialect) -> Option<Loaded> {
    let project = directory(slot, "project")?;
    let mut entries = names(&project, 2)?;
    let (config, config_id) = match render::location(dialect).split_once('/') {
        Some((child, file)) => {
            entries.take(child)?;
            let dir = directory(&project, child)?;
            only(&dir, file)?;
            read(&dir, file)?
        }
        None => read(&project, &entries.take(render::location(dialect))?)?,
    };
    render::declaration(dialect, &config)?;
    let (skill, skill_id) = if entries.is_empty() {
        (None, None)
    } else {
        let root = directory(&project, &entries.take(render::skill_root(dialect))?)?;
        only(&root, "skills")?;
        let skills = directory(&root, "skills")?;
        let name = names(&skills, 1)?.pop_first()?;
        let package = directory(&skills, &name)?;
        only(&package, "SKILL.md")?;
        let (bytes, id) = read(&package, "SKILL.md")?;
        let skill = Skill::parse(String::from_utf8(bytes).ok()?)?;
        if name != skill.name {
            return None;
        }
        (Some(skill), Some(id))
    };
    Some(Loaded {
        project: Project { config, skill },
        config_id,
        skill_id,
    })
}

pub(super) fn stage(slot: &File, dialect: Dialect, files: &Project) -> Option<()> {
    let project = create(slot, "project")?;
    match render::location(dialect).split_once('/') {
        Some((child, name)) => write(&create(&project, child)?, name, &files.config)?,
        None => write(&project, render::location(dialect), &files.config)?,
    }
    if let Some(skill) = &files.skill {
        let root = create(&project, render::skill_root(dialect))?;
        let skills = create(&root, "skills")?;
        let package = create(&skills, &skill.name)?;
        write(&package, "SKILL.md", skill.markdown.as_bytes())?;
        skills.sync_all().ok()?;
        root.sync_all().ok()?;
    }
    project.sync_all().ok()?;
    slot.sync_all().ok()
}
