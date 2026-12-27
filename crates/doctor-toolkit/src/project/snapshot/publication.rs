//! A checked project stays in a disposable sibling until the user accepts
//! the report. Nothing from the rehearsal (STR, TOC or ZIP) is published.
use super::*;
use crate::{container::ustream::StreamLayout, mods::ModArchive};
use sha2::{Digest, Sha256};
use std::sync::Arc;

pub struct Publication {
    plan: Arc<Transfer>,
    choices: Vec<Option<Decision>>,
    out: PathBuf,
    staging: Staging,
    files: BTreeMap<PathBuf, [u8; 32]>,
    pub changes: usize,
    pub assembly: Vec<String>,
    pub archive: Option<crate::mods::BuildReport>,
    pub sources: BTreeMap<ResourceKey, String>,
    pub skipped: Vec<ResourceKey>,
    /// Copies earlier transfers left beside the destination.
    pub leftovers: Vec<Leftover>,
}

fn signature(root: &Path) -> Result<BTreeMap<PathBuf, [u8; 32]>> {
    let mut files = BTreeMap::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let metadata = fs::symlink_metadata(&dir).map_err(|e| Error::io(&dir, e))?;
        if !metadata.is_dir() {
            return Err(invalid("unexpected staged project path"));
        }
        for item in fs::read_dir(&dir).map_err(|e| Error::io(&dir, e))? {
            work::check()?;
            let entry = item.map_err(|e| Error::io(&dir, e))?;
            let path = entry.path();
            let kind = entry.file_type().map_err(|e| Error::io(&path, e))?;
            if kind.is_dir() {
                pending.push(path);
            } else if kind.is_file() {
                let mut file = fs::File::open(&path).map_err(|e| Error::io(&path, e))?;
                let mut hash = Sha256::new();
                std::io::copy(&mut file, &mut hash).map_err(|e| Error::io(&path, e))?;
                files.insert(path, hash.finalize().into());
            } else {
                return Err(invalid("unexpected link in staged project"));
            }
        }
    }
    Ok(files)
}

impl Publication {
    pub fn matches(&self, plan: &Arc<Transfer>, choices: &[Option<Decision>], out: &Path) -> bool {
        Arc::ptr_eq(&self.plan, plan) && self.choices == choices && self.out == out
    }

    /// Check all inputs and the staged files again, then expose precisely
    /// the directory used for the successful assembly and archive rehearsal.
    pub fn publish(&self) -> Result<Project> {
        let target = GameInstance::open_database(&self.plan.target)?;
        let (fresh, _, source) = Transfer::read(&self.plan.root, &target)?;
        let out = destination(&self.out, &source, &target)?;
        let root = self.staging.path().join(PROJECT);
        if fresh != *self.plan
            || out.parent() != self.staging.path().parent()
            || signature(&root)? != self.files
        {
            return Err(invalid(
                "project, snapshot or staged files changed, check again",
            ));
        }
        publish(&root, out)
    }
}

fn verify_assembly(
    game: &GameInstance,
    ws: &Workspace,
    structure: &Structure,
    dir: &Path,
) -> Result<()> {
    let mut expected = BTreeMap::<&str, Vec<(&ResourceKey, Option<&Blob>)>>::new();
    for change in ws.changes().filter(|c| !c.removed) {
        expected
            .entry(&change.key.stream)
            .or_default()
            .push((&change.key, Some(&change.payload)));
    }
    for key in &structure.affected {
        expected.entry(&key.stream).or_default().push((key, None));
    }
    for (name, edits) in expected {
        work::check()?;
        let relative = match ws.new_stream(name) {
            Some(stream) => stream.rel_path(),
            None => game
                .find_stream(name)
                .map(|index| game.streams()[index].rel_path.clone())
                .ok_or_else(|| invalid(format!("unknown stream {name}")))?,
        };
        let path = dir.join(relative);
        let bytes = fs::read(&path).map_err(|e| Error::io(&path, e))?;
        let layout = StreamLayout::parse(&bytes)?;
        for (key, blob) in edits {
            let actual = key
                .find_in(&layout)
                .map(|r| layout.resource_data(&bytes, r).map(|b| Blob::of(&b)))
                .transpose()?;
            if actual.as_ref() != blob {
                return Err(invalid(format!("assembly differs for {key}")));
            }
        }
    }
    Ok(())
}

fn rehearse(
    project: &Project,
    game: &GameInstance,
    ws: &Workspace,
    structure: &Structure,
    dir: &Path,
) -> Result<(Vec<String>, Option<crate::mods::BuildReport>)> {
    if ws.is_empty() {
        return Ok((Vec::new(), None));
    }
    let output = dir.join("assembly");
    let assembly = project.assemble(game, ws, &output)?;
    verify_assembly(game, ws, structure, &output)?;
    let path = dir.join("transfer.zip");
    let report = project.build_mod_on(game, ws, &path, None)?;
    let mut archive = ModArchive::open(&path)?;
    archive.verify()?;
    let manifest = archive.manifest();
    if manifest.id != project.config.project.id
        || manifest.resources.len() != ws.changes().count()
        || manifest.streams.len() != ws.new_streams().count()
        || manifest
            .streams
            .iter()
            .any(|s| ws.new_stream(&s.name) != Some(s))
        || manifest.resources.iter().any(|r| {
            ws.change(&r.key).is_none_or(|c| {
                r.removed != c.removed
                    || r.added != c.added
                    || (!r.removed && !r.is_delta() && r.payload != c.payload)
            })
        })
    {
        return Err(invalid("archive differs from transferred workspace"));
    }
    Ok((assembly.written, Some(report)))
}

impl Transfer {
    pub fn review(
        self: &Arc<Self>,
        choices: &[Option<Decision>],
        out: &Path,
    ) -> Result<Publication> {
        let (staging, game, place) = self.stage(choices, out)?;
        let root = staging.path().join(PROJECT);
        let project = Project::open(&root)?;
        let ws = project.workspace(&game)?;
        let (assembly, archive) = work::on_copy(|| {
            let trial =
                tempfile::tempdir_in(staging.path()).map_err(|e| Error::io(staging.path(), e))?;
            rehearse(&project, &game, &ws, &self.structure, trial.path())
        })?;
        let mut sources = BTreeMap::new();
        for (id, entry, _) in project.entries() {
            for key in &entry.keys {
                sources.entry(key.clone()).or_insert_with(|| id.clone());
            }
        }
        let skipped = self
            .rows
            .iter()
            .zip(choices)
            .filter(|(_, choice)| matches!(choice, Some(Decision::Skip)))
            .map(|(row, _)| row.change.key.clone())
            .collect();
        let changes = ws.changes().count();
        drop(ws);
        let files = signature(&root)?;
        Ok(Publication {
            plan: Arc::clone(self),
            choices: choices.to_vec(),
            out: out.into(),
            staging,
            files,
            changes,
            assembly,
            archive,
            sources,
            skipped,
            leftovers: place.parent().map(leftovers).unwrap_or_default(),
        })
    }
}
