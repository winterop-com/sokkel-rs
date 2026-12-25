//! Where plugins are.

use std::collections::HashMap;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use crate::manifest::{Manifest, is_id};

/// The folder every app on this machine can share, in this home: a plugin put there is found by
/// each app that looks in it, and enabled in each by itself.
///
/// ```
/// let common = sokkel_plugins::common_folder("/home/ada".as_ref());
/// assert_eq!(common, std::path::Path::new("/home/ada/.local/share/sokkel/plugins"));
/// ```
pub fn common_folder(home: &Path) -> PathBuf {
    home.join(".local/share/sokkel/plugins")
}

/// Where a plugin was found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Origin {
    /// A folder with a `plugin.json`.
    Folder(PathBuf),
    /// A program on the `PATH`, which prints its manifest when it is run with `manifest`.
    Program(PathBuf),
}

/// A plugin that was found. Nothing of it has been run.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    /// The folder's name, or the program's without the prefix. It is what the plugin is known by.
    pub id: String,
    /// Where it is.
    pub origin: Origin,
    /// What it says of itself or what is wrong with it. None for a program: it is asked once the
    /// plugin is enabled.
    pub manifest: Option<Result<Manifest, String>>,
}

/// The plugins in these folders, the first folder first and each by name. Of two with one id the
/// first counts, and the other says so.
pub fn in_folders<P: AsRef<Path>>(folders: impl IntoIterator<Item = P>) -> Vec<Found> {
    let mut all = Vec::new();
    let mut ids: HashMap<String, PathBuf> = HashMap::new();
    for folder in folders {
        let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
        let mut inside: Vec<PathBuf> = entries
            .map(|entry| entry.path())
            .filter(|path| path.is_dir())
            .collect();
        inside.sort();
        for path in inside {
            let Some(id) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            if id.starts_with('.') {
                continue;
            }
            let id = id.to_owned();
            let manifest = if !is_id(&id) {
                Err("its folder's name is not of lowercase letters, digits and hyphens".to_owned())
            } else if let Some(first) = ids.get(&id) {
                Err(format!("the one in {} comes first", first.display()))
            } else {
                ids.insert(id.clone(), path.clone());
                std::fs::read_to_string(path.join("plugin.json"))
                    .map_err(|error| error.to_string())
                    .and_then(|json| Manifest::parse(&json))
                    .map_err(|why| format!("plugin.json: {why}"))
            };
            all.push(Found {
                id,
                origin: Origin::Folder(path),
                manifest: Some(manifest),
            });
        }
    }
    all
}

/// The programs called `prefix` and an id in these folders, such as those of the `PATH`; the first of
/// each id. A folder that is not a full path is passed over.
pub fn on_path(prefix: &str, folders: impl IntoIterator<Item = PathBuf>) -> Vec<Found> {
    let mut all: Vec<Found> = Vec::new();
    for folder in folders.into_iter().filter(|folder| folder.is_absolute()) {
        let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
        let mut inside: Vec<(String, PathBuf)> = entries
            .filter_map(|entry| {
                let name = entry.file_name().into_string().ok()?;
                let id = name.strip_prefix(prefix).filter(|id| is_id(id))?;
                let about = std::fs::metadata(entry.path()).ok()?;
                let runs = about.is_file() && about.permissions().mode() & 0o111 != 0;
                runs.then(|| (id.to_owned(), entry.path()))
            })
            .collect();
        inside.sort();
        for (id, program) in inside {
            if all.iter().all(|found| found.id != id) {
                all.push(Found {
                    id,
                    origin: Origin::Program(program),
                    manifest: None,
                });
            }
        }
    }
    all
}
