use super::{Project, Projects};
use crate::{
    archive,
    edits::ChangedFile,
    files::{self, Problem, Result},
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    fs,
    io::Read,
    path::{Path, PathBuf},
};
use tokio_util::sync::CancellationToken;
use zip::ZipArchive;

const LIMIT: u64 = 128 * 1024 * 1024;
const FILE_LIMIT: usize = 20_000;

fn checkpoint_name(id: &str) -> bool {
    id.len() == 12 && id.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn directory(projects: &Projects, project: &Project) -> PathBuf {
    projects.home.join("checkpoints").join(&project.id)
}

fn path(projects: &Projects, project: &Project, id: &str) -> Result<PathBuf> {
    if !checkpoint_name(id) {
        return Err(Problem::new(404, "Checkpoint not found."));
    }
    Ok(directory(projects, project).join(format!("{id}.zip")))
}

pub struct Snapshot {
    pub id: String,
    pub created_at: String,
    path: PathBuf,
    saved: bool,
}

impl Snapshot {
    pub fn keep(mut self) {
        self.saved = true;
    }

    fn preserve(mut self, error: Problem) -> Problem {
        let backup = self.path.with_extension("recovery.zip");
        if fs::rename(&self.path, &backup).is_ok() {
            self.path = backup;
        }
        self.saved = true;
        Problem::new(
            error.status.as_u16(),
            format!(
                "{} Recovery archive: {}",
                error.message,
                self.path.display()
            ),
        )
    }
}

impl Drop for Snapshot {
    fn drop(&mut self) {
        if !self.saved {
            let _ = fs::remove_file(&self.path);
        }
    }
}

fn capture(projects: &Projects, project: &Project, cancel: &CancellationToken) -> Result<Snapshot> {
    let id = files::short_id(12);
    let created_at = files::now();
    let output = path(projects, project, &id)?;
    let home = dunce::canonicalize(&projects.home)?;
    if let Ok(relative) = home.strip_prefix(&project.root)
        && relative
            .components()
            .all(|part| part.as_os_str().to_str().is_some_and(files::visible_name))
    {
        return Err(Problem::new(
            422,
            "The Freeflow data folder is inside the project files.",
        ));
    }
    fs::create_dir_all(output.parent().expect("checkpoint directory"))?;
    archive::zip_files(&project.root, &output, files::visible_name, LIMIT, cancel)?;
    Ok(Snapshot {
        id,
        created_at,
        path: output,
        saved: false,
    })
}

pub fn prune(projects: &Projects, project: &Project, keep: &HashSet<&str>) {
    let Ok(entries) = fs::read_dir(directory(projects, project)) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if let Some(id) = name.to_str().and_then(|name| name.strip_suffix(".zip"))
            && checkpoint_name(id)
            && !keep.contains(id)
        {
            let _ = fs::remove_file(entry.path());
        }
    }
}

fn within_limit(total: &mut u64, size: u64) -> Result<()> {
    *total = total.saturating_add(size);
    if *total > LIMIT {
        return Err(Problem::new(
            413,
            "A project checkpoint can cover up to 128 MiB of files.",
        ));
    }
    Ok(())
}

fn contents(file: impl Read, size: u64) -> Result<Vec<u8>> {
    let mut bytes = Vec::with_capacity(size as usize);
    file.take(size + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 != size {
        return Err(Problem::new(
            409,
            "The project files changed during the checkpoint check.",
        ));
    }
    Ok(bytes)
}

fn compare(
    project: &Project,
    snapshot: &Path,
    cancel: &CancellationToken,
) -> Result<Vec<ChangedFile>> {
    let file = fs::File::open(snapshot).map_err(|error| {
        if files::missing(&error) {
            Problem::new(404, "The saved project checkpoint is no longer available.")
        } else {
            error.into()
        }
    })?;
    let mut zip = ZipArchive::new(file).map_err(Problem::internal)?;
    if zip.len() > FILE_LIMIT {
        return Err(Problem::new(
            413,
            "This checkpoint contains too many files.",
        ));
    }
    let mut saved = BTreeMap::new();
    let mut total_saved = 0;
    for index in 0..zip.len() {
        let file = zip.by_index(index).map_err(Problem::internal)?;
        within_limit(&mut total_saved, file.size())?;
        files::relative_parts(file.name())?;
        if !file.is_file() || saved.insert(file.name().to_owned(), index).is_some() {
            return Err(Problem::new(
                422,
                "The saved checkpoint has an invalid file list.",
            ));
        }
    }
    let current = files::walk(&project.root, files::visible_name, false, FILE_LIMIT)?;
    if current.truncated {
        return Err(Problem::new(
            413,
            "The project contains too many files to restore safely.",
        ));
    }
    let current: BTreeSet<_> = current.entries.into_iter().map(|file| file.path).collect();
    let paths: BTreeSet<_> = current.iter().chain(saved.keys()).collect();
    let mut total_current = 0;
    let mut changes = vec![];
    let mut seen_on_windows = HashSet::new();
    for name in paths {
        if cancel.is_cancelled() {
            return Err(Problem::new(409, "Checkpoint check canceled."));
        }
        if cfg!(windows) && !seen_on_windows.insert(name.to_lowercase()) {
            return Err(Problem::new(
                409,
                "Two checkpoint paths differ only in letter case.",
            ));
        }
        let target = files::project_file(&project.root, name, true)?;
        let mode = super::file_mode(&target, current.contains(name))?;
        let before = if current.contains(name) {
            let file = fs::File::open(target)?;
            let size = file.metadata()?.len();
            within_limit(&mut total_current, size)?;
            Some(contents(file, size)?)
        } else {
            None
        };
        let (after, mode) = if let Some(index) = saved.get(name) {
            let file = zip.by_index(*index).map_err(Problem::internal)?;
            let size = file.size();
            let mode = if before.is_none() {
                file.unix_mode().unwrap_or(mode) & 0o777
            } else {
                mode
            };
            (Some(contents(file, size)?), mode)
        } else {
            (None, mode)
        };
        if before != after {
            changes.push(ChangedFile {
                path: name.clone(),
                before,
                after,
                mode,
            });
        }
    }
    Ok(changes)
}

pub fn report(changes: &[ChangedFile]) -> Value {
    let inputs = changes
        .iter()
        .map(|file| {
            json!([
                file.path,
                file.mode,
                file.before.as_ref().map(files::revision),
                file.after.as_ref().map(files::revision)
            ])
        })
        .collect::<Vec<_>>();
    json!({
        "revision":files::revision(json!(inputs).to_string()),
        "files":changes.iter().map(|file| json!({
            "path":file.path, "exists":file.after.is_some(),
            "action": if file.after.is_none() { "remove" } else if file.before.is_none() { "add" } else { "replace" }
        })).collect::<Vec<_>>(),
    })
}

impl Projects {
    pub fn capture_checkpoint(
        &self,
        project: &Project,
        cancel: &CancellationToken,
    ) -> Result<Snapshot> {
        let _guard = self.writes.lock().unwrap();
        capture(self, project, cancel)
    }

    pub fn review_checkpoint(
        &self,
        project: &Project,
        id: &str,
        cancel: &CancellationToken,
    ) -> Result<Value> {
        let _guard = self.writes.lock().unwrap();
        Ok(report(&compare(
            project,
            &path(self, project, id)?,
            cancel,
        )?))
    }

    pub fn restore_checkpoint(
        &self,
        project: &Project,
        id: &str,
        reviewed: &str,
        cancel: &CancellationToken,
        commit: impl FnOnce(&Snapshot) -> Result<()>,
    ) -> Result<Value> {
        let mut history = self.writes.lock().unwrap();
        let snapshot = path(self, project, id)?;
        let mut actual = report(&compare(project, &snapshot, cancel)?);
        if actual["revision"] != reviewed {
            return Err(Problem::new(
                409,
                "The project changed after review. Review the checkpoint again.",
            ));
        }
        if actual["files"].as_array().is_some_and(Vec::is_empty) {
            return Ok(actual);
        }
        let recovery = capture(self, project, cancel)?;
        let changes = compare(project, &snapshot, cancel)?;
        if report(&changes)["revision"] != reviewed {
            return Err(Problem::new(
                409,
                "The project changed while saving the recovery checkpoint. Review the changes again.",
            ));
        }
        if let Err(error) = self.apply_changes_inner(project, &changes) {
            return Err(if error.status.as_u16() == 500 {
                recovery.preserve(error)
            } else {
                error
            });
        }
        if let Err(error) = commit(&recovery) {
            let rollback: Vec<_> = changes.iter().map(ChangedFile::reversed).collect();
            if self.apply_changes_inner(project, &rollback).is_err() {
                return Err(recovery.preserve(Problem::new(
                    500,
                    format!("The restore could not be rolled back. {}", error.message),
                )));
            }
            return Err(error);
        }
        actual["recovery"] = json!(recovery.id);
        recovery.keep();
        history.record(&project.id, changes);
        Ok(actual)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restores_binary_and_text_project_files_only_after_matching_review() {
        let sandbox = tempfile::tempdir().unwrap();
        let root = sandbox.path().join("app");
        fs::create_dir_all(root.join("assets")).unwrap();
        fs::write(
            root.join("pubspec.yaml"),
            "name: example\nenvironment:\n  sdk: ^3.8.0\nflutter:\n  sdk: flutter\n",
        )
        .unwrap();
        fs::write(root.join("assets/brand.png"), [0_u8, 24, 255]).unwrap();
        fs::write(root.join("notes.md"), b"before\r\n").unwrap();
        fs::write(root.join(".env"), b"old-local-value").unwrap();
        let projects = Projects::new(sandbox.path().join("home"));
        let project = projects.import_folder(root.to_str().unwrap()).unwrap();
        let token = CancellationToken::new();
        let checkpoint = projects.capture_checkpoint(&project, &token).unwrap();
        let id = checkpoint.id.clone();
        checkpoint.keep();
        fs::remove_file(root.join("assets/brand.png")).unwrap();
        fs::write(root.join("notes.md"), b"manual").unwrap();
        fs::write(root.join("later.txt"), b"later").unwrap();
        fs::write(root.join(".env"), b"current-local-value").unwrap();
        let plan = projects.review_checkpoint(&project, &id, &token).unwrap();
        assert_eq!(plan["files"].as_array().unwrap().len(), 3);
        fs::write(root.join("later.txt"), b"newer").unwrap();
        let stale = projects
            .restore_checkpoint(
                &project,
                &id,
                plan["revision"].as_str().unwrap(),
                &token,
                |_| panic!("Stale reviews must stop before committing"),
            )
            .unwrap_err();
        assert_eq!(stale.status.as_u16(), 409);
        assert_eq!(fs::read(root.join("notes.md")).unwrap(), b"manual");
        let plan = projects.review_checkpoint(&project, &id, &token).unwrap();
        let result = projects
            .restore_checkpoint(
                &project,
                &id,
                plan["revision"].as_str().unwrap(),
                &token,
                |_| Ok(()),
            )
            .unwrap();
        assert!(result["recovery"].is_string());
        assert_eq!(
            fs::read(root.join("assets/brand.png")).unwrap(),
            [0_u8, 24, 255]
        );
        assert_eq!(fs::read(root.join("notes.md")).unwrap(), b"before\r\n");
        assert!(!root.join("later.txt").exists());
        assert_eq!(fs::read(root.join(".env")).unwrap(), b"current-local-value");
        let journal = projects.edit_history(&project);
        projects
            .replay_edit(&project, "undo", journal["revision"].as_str().unwrap())
            .unwrap();
        assert_eq!(fs::read(root.join("later.txt")).unwrap(), b"newer");
        assert!(!root.join("assets/brand.png").exists());
    }
}
