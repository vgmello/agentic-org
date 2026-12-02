//! Verify when a directory's native mask already denies a target in the same tree.

use std::collections::{BTreeMap, BTreeSet};
use std::io::ErrorKind;
use std::path::Path;

use org_agent_runtime::{PathPattern, SpecPath};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TargetKind {
    Directory,
    File,
    Absent,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct ReadDenyCoverage {
    covered_paths: BTreeMap<SpecPath, (SpecPath, TargetKind)>,
    writable_roots: BTreeSet<SpecPath>,
}

impl ReadDenyCoverage {
    pub(super) fn launch_facts(&self) -> BTreeMap<SpecPath, SpecPath> {
        self.covered_paths
            .iter()
            .map(|(path, (directory, _))| (path.clone(), directory.clone()))
            .collect()
    }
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
    let covered_paths = patterns
        .iter()
        .filter_map(|pattern| {
            let raw = pattern.as_str();
            literal_path(raw.strip_suffix("/**").unwrap_or(raw))
        })
        .filter_map(|target| {
            let path = Path::new(target.as_str());
            let directory = directories
                .iter()
                .find(|dir| **dir != target && path.starts_with(dir.as_str()))?;
            let kind = covered_kind(path, Path::new(directory.as_str()))?;
            Some((target, (directory.clone(), kind)))
        })
        .collect();
    ReadDenyCoverage {
        covered_paths,
        writable_roots: writable_roots.clone(),
    }
}

pub(super) fn is_stale(coverage: &ReadDenyCoverage) -> bool {
    if coverage.covered_paths.is_empty() {
        return false;
    }
    !canonical_roots(&coverage.writable_roots)
        || coverage
            .covered_paths
            .iter()
            .any(|(target, (directory, kind))| {
                let dir = Path::new(directory.as_str());
                !is_canonical_directory(dir)
                    || covered_kind(Path::new(target.as_str()), dir) != Some(*kind)
            })
}

fn canonical_roots(roots: &BTreeSet<SpecPath>) -> bool {
    roots
        .iter()
        .all(|root| org_platform::fs::canonical_directory_or_missing(Path::new(root.as_str())))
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

fn covered_kind(path: &Path, directory: &Path) -> Option<TargetKind> {
    // For an absent target, check the nearest existing ancestor. It must remain a canonical
    // directory inside the protected tree. Keep explicit masks for links and other node types.
    for part in path
        .ancestors()
        .take_while(|part| part.starts_with(directory))
    {
        match part.symlink_metadata() {
            Ok(entry) => {
                if !part.canonicalize().is_ok_and(|real| real == part) {
                    return None;
                }
                return match (part == path, entry.is_dir(), entry.is_file()) {
                    (true, true, _) => Some(TargetKind::Directory),
                    (true, _, true) => Some(TargetKind::File),
                    (false, true, _) => Some(TargetKind::Absent),
                    _ => None,
                };
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(_) => return None,
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn captures_canonical_contained_targets_and_refuses_links_or_writable_overlap() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().canonicalize().unwrap();
        let denied = root.join("mock-denied");
        let nested = denied.join("office");
        let sibling = root.join("independent");
        std::fs::create_dir_all(&nested).unwrap();
        let child = nested.join("child");
        std::fs::write(&child, b"mock guarded file").unwrap();
        std::fs::write(&sibling, b"separate mock guarded file").unwrap();
        let alias = denied.join("alias");
        org_platform::fs::create_symlink(&sibling, &alias).unwrap();
        let dangling = denied.join("dangling");
        org_platform::fs::create_symlink(&root.join("missing-external"), &dangling).unwrap();
        let missing = nested.join("future/target");
        let paths = [
            format!("{}/**", denied.display()),
            format!("{}/**", nested.display()),
            child.display().to_string(),
            alias.display().to_string(),
            dangling.join("target").display().to_string(),
            sibling.display().to_string(),
            missing.display().to_string(),
        ];
        let patterns: Vec<_> = paths
            .iter()
            .map(|path| PathPattern::try_from(path.as_str()).unwrap())
            .collect();
        let coverage = capture(&patterns, &BTreeSet::new());
        let expected = [&nested, &child, &missing]
            .into_iter()
            .map(|path| {
                (
                    SpecPath::new(path).unwrap(),
                    SpecPath::new(&denied).unwrap(),
                )
            })
            .collect();
        assert_eq!(coverage.launch_facts(), expected);
        assert!(!is_stale(&coverage));
        assert!(
            capture(&patterns, &BTreeSet::from([SpecPath::new(&root).unwrap()]))
                .launch_facts()
                .is_empty()
        );
        let optional_root = sibling.join("logs/refs/heads/task");
        let missing_root_path = root.join("unused-repository/logs/refs/heads/task");
        let allowed = BTreeSet::from([SpecPath::new(&missing_root_path).unwrap()]);
        let with_missing = capture(&patterns, &allowed);
        assert_eq!(with_missing.launch_facts(), expected);
        assert!(!is_stale(&with_missing));
        std::fs::create_dir_all(&missing_root_path).unwrap();
        assert!(!is_stale(&with_missing));

        let under_file = BTreeSet::from([SpecPath::new(&optional_root).unwrap()]);
        assert!(capture(&patterns, &under_file).launch_facts().is_empty());
        let overlapping = BTreeSet::from([SpecPath::new(&missing).unwrap()]);
        assert!(capture(&patterns, &overlapping).launch_facts().is_empty());

        std::fs::remove_dir_all(root.join("unused-repository")).unwrap();
        let outside = tempfile::tempdir().unwrap();
        let real_outside = outside.path().canonicalize().unwrap();
        std::fs::create_dir_all(real_outside.join("logs/refs/heads")).unwrap();
        org_platform::fs::create_symlink(&real_outside, &root.join("unused-repository")).unwrap();
        assert!(is_stale(&with_missing));
        assert!(capture(&patterns, &allowed).launch_facts().is_empty());
        let dangling_root = BTreeSet::from([SpecPath::new(&dangling.join("target")).unwrap()]);
        assert!(capture(&patterns, &dangling_root).launch_facts().is_empty());

        std::fs::remove_file(child).unwrap();
        assert!(is_stale(&coverage));
    }
}
