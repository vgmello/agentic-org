//! Verify when a directory's native mask already denies a concrete file in the same tree.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use org_agent_runtime::{PathPattern, SpecPath};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct ReadDenyCoverage {
    pub(super) files: BTreeMap<SpecPath, SpecPath>,
    writable_roots: BTreeSet<SpecPath>,
}

pub(super) fn capture(
    patterns: &[PathPattern],
    writable_roots: &BTreeSet<SpecPath>,
) -> ReadDenyCoverage {
    if !canonical_roots(writable_roots) {
        return ReadDenyCoverage::default();
    }
    let directories: BTreeSet<_> = patterns
        .iter()
        .filter_map(|pattern| literal_path(pattern.as_str().strip_suffix("/**")?))
        .filter(|directory| {
            let dir = Path::new(directory.as_str());
            writable_roots.iter().all(|root| {
                let writable = Path::new(root.as_str());
                !dir.starts_with(writable) && !writable.starts_with(dir)
            }) && is_canonical_directory(dir)
        })
        .collect();

    let files = patterns
        .iter()
        .filter_map(|pattern| literal_path(pattern.as_str()))
        .filter_map(|file| {
            let path = Path::new(file.as_str());
            let parent = directories
                .iter()
                .find(|dir| path.starts_with(dir.as_str()))?;
            is_canonical_file(path).then(|| (file, parent.clone()))
        })
        .collect();
    ReadDenyCoverage {
        files,
        writable_roots: writable_roots.clone(),
    }
}

pub(super) fn is_stale(coverage: &ReadDenyCoverage) -> bool {
    if coverage.files.is_empty() {
        return false;
    }
    !canonical_roots(&coverage.writable_roots)
        || coverage.files.iter().any(|(file, directory)| {
            !is_canonical_directory(Path::new(directory.as_str()))
                || !is_canonical_file(Path::new(file.as_str()))
        })
}

fn canonical_roots(roots: &BTreeSet<SpecPath>) -> bool {
    roots
        .iter()
        .all(|root| is_canonical_directory(Path::new(root.as_str())))
}

fn literal_path(path: &str) -> Option<SpecPath> {
    if path.contains(['*', '?', '[', ']']) {
        return None;
    }
    SpecPath::try_from(path).ok().filter(|path| !path.is_root())
}

fn is_canonical_directory(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|entry| entry.is_dir())
        && path.canonicalize().is_ok_and(|real| real == path)
}

fn is_canonical_file(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|entry| entry.is_file())
        && path.canonicalize().is_ok_and(|real| real == path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn captures_existing_contained_files_and_refuses_ambiguous_or_writable_directories() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        let denied = root.join("mock-denied");
        let sibling = root.join("independent");
        std::fs::create_dir(&denied).unwrap();
        let child = denied.join("child");
        std::fs::write(&child, b"mock guarded file").unwrap();
        std::fs::write(&sibling, b"separate mock guarded file").unwrap();
        let alias = denied.join("alias");
        org_platform::fs::create_symlink(&sibling, &alias).unwrap();
        let absent = denied.join("missing");
        let paths = [
            format!("{}/**", denied.display()),
            child.display().to_string(),
            alias.display().to_string(),
            sibling.display().to_string(),
            absent.display().to_string(),
        ];
        let patterns: Vec<_> = paths
            .iter()
            .map(|path| PathPattern::try_from(path.as_str()).unwrap())
            .collect();
        let coverage = capture(&patterns, &BTreeSet::new());
        assert_eq!(
            coverage.files,
            BTreeMap::from([(
                SpecPath::new(&child).unwrap(),
                SpecPath::new(&denied).unwrap()
            )])
        );
        assert!(!is_stale(&coverage));
        assert!(
            capture(&patterns, &BTreeSet::from([SpecPath::new(&root).unwrap()]))
                .files
                .is_empty()
        );
        std::fs::remove_file(child).unwrap();
        assert!(is_stale(&coverage));
    }
}
