//! Loads workflow definitions from `<workspace>/.otto/workflows/`.
//!
//! Every read goes through a pinned [`otto_fs::root::Root`], so a symbolic
//! link or `..` cannot reach outside the directory, and every file is
//! bounded by [`crate::spec::MAX_DOCUMENT_BYTES`]. A `templateRef` names
//! another file of the same directory; the referenced `WorkflowTemplate`s
//! are snapshotted into the run's [`Bundle`] at submit time, so editing a
//! file later never changes a run that already started.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};

use otto_fs::root::Root;

use crate::spec::{Document, Kind, MAX_DOCUMENT_BYTES};
use crate::validate::{Bundle, valid_name};

/// The workspace-relative directory of definition files.
pub const DIRECTORY: &str = ".otto/workflows";

// SECTION: files

/// The definitions directory of `workspace`.
pub fn directory(workspace: &str) -> PathBuf {
    Path::new(workspace).join(DIRECTORY)
}

/// Reads `<name>.yaml` (or `.yml`) from the definitions directory.
fn read_named(workspace: &str, name: &str) -> Result<String, String> {
    if !valid_name(name) {
        return Err(format!(
            "workflow name {name:?} must be 1-63 letters, digits, '-' or '_'"
        ));
    }
    let root = Root::open(&directory(workspace))
        .map_err(|_| format!("no workflow definitions: {DIRECTORY} does not exist"))?;
    for extension in ["yaml", "yml"] {
        let file = format!("{name}.{extension}");
        match read_bounded(&root, Path::new(&file)) {
            Ok(text) => return Ok(text),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(format!("read {DIRECTORY}/{file}: {error}")),
        }
    }
    Err(format!("no workflow definition {DIRECTORY}/{name}.yaml"))
}

/// Reads one regular file below `root`, refusing links and large files.
fn read_bounded(root: &Root, name: &Path) -> std::io::Result<String> {
    let file = root.open_file(
        name,
        nix::fcntl::OFlag::O_RDONLY | nix::fcntl::OFlag::O_NONBLOCK,
        nix::sys::stat::Mode::empty(),
    )?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(std::io::Error::other("not a regular file"));
    }
    let limit = MAX_DOCUMENT_BYTES as u64;
    if metadata.len() > limit {
        return Err(std::io::Error::other(format!(
            "larger than {} KiB",
            MAX_DOCUMENT_BYTES / 1024
        )));
    }
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(std::io::Error::other("file grew while reading"));
    }
    String::from_utf8(bytes).map_err(|_| std::io::Error::other("not UTF-8 text"))
}

/// The names of the definition files, sorted, for listing.
pub fn names(workspace: &str) -> Vec<String> {
    let Ok(root) = Root::open(&directory(workspace)) else {
        return Vec::new();
    };
    let Ok(entries) = root.read_dir(Path::new(".")) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .into_iter()
        .filter(|entry| entry.is_regular)
        .filter_map(|entry| {
            let name = entry.name.to_str()?.to_string();
            let stem = name
                .strip_suffix(".yaml")
                .or_else(|| name.strip_suffix(".yml"))?;
            valid_name(stem).then(|| stem.to_string())
        })
        .collect();
    names.sort();
    names.dedup();
    names
}

// SECTION: bundles

/// The most `WorkflowTemplate` files one run may reference.
pub const MAX_REFS: usize = 32;

/// Loads the definition `<name>.yaml` and every template it references.
pub fn load_named(workspace: &str, name: &str) -> Result<Bundle, String> {
    let text = read_named(workspace, name)?;
    load_text(workspace, &text)
}

/// Parses `text` as a definition and loads the `WorkflowTemplate` files its
/// `templateRef`s name, transitively, from the definitions directory.
pub fn load_text(workspace: &str, text: &str) -> Result<Bundle, String> {
    let document = crate::spec::parse(text)?;
    let mut refs: BTreeMap<String, Document> = BTreeMap::new();
    let mut pending: Vec<String> = referenced(&document);
    while let Some(name) = pending.pop() {
        if refs.contains_key(&name) || name == document.metadata.name {
            continue;
        }
        if refs.len() >= MAX_REFS {
            return Err(format!("more than {MAX_REFS} referenced WorkflowTemplates"));
        }
        let text = read_named(workspace, &name)
            .map_err(|error| format!("templateRef {name:?}: {error}"))?;
        let template =
            crate::spec::parse(&text).map_err(|error| format!("templateRef {name:?}: {error}"))?;
        if template.kind != Kind::WorkflowTemplate {
            return Err(format!("templateRef {name:?} is not a WorkflowTemplate"));
        }
        if template.metadata.name != name {
            return Err(format!(
                "{DIRECTORY}/{name}.yaml declares metadata.name {:?}",
                template.metadata.name
            ));
        }
        pending.extend(referenced(&template));
        refs.insert(name, template);
    }
    Ok(Bundle { document, refs })
}

/// The `WorkflowTemplate` names a document's calls reference.
fn referenced(document: &Document) -> Vec<String> {
    let mut names = Vec::new();
    for template in &document.spec.templates {
        let calls: Vec<crate::spec::Call<'_>> = match (&template.dag, &template.steps) {
            (Some(dag), _) => dag.tasks.iter().map(|t| t.call()).collect(),
            (_, Some(groups)) => groups.iter().flatten().map(|s| s.call()).collect(),
            _ => Vec::new(),
        };
        for call in calls {
            if let Some(reference) = call.template_ref {
                names.push(reference.name.clone());
            }
        }
    }
    names
}

#[cfg(test)]
mod tests;
