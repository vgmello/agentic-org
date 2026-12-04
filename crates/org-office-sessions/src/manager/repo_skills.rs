//! Task-local skill catalog for managed Codex sessions that start in the private home.

use std::fmt::Write;
use std::path::Path;

use org_agent_runtime::SessionSpec;

pub(super) fn append_worktree_skills(spec: &mut SessionSpec, root: &Path) {
    append_catalog(&mut spec.repository_instructions, root);
}

fn append_catalog(instructions: &mut String, root: &Path) {
    let directory = root.join(".agents/skills");
    let Ok(relative) = directory.strip_prefix("/") else {
        return;
    };
    let Ok(entries) = org_platform::fs::open_directory_beneath(Path::new("/"), relative)
        .and_then(org_platform::posix::Entries::of)
    else {
        return;
    };
    // Bound startup work even for an untrusted repository with a very large skills tree.
    let mut names = Vec::new();
    for (i, entry) in entries.enumerate() {
        if i >= 256 {
            return;
        }
        let Some(name) = entry.ok().and_then(|s| s.into_string().ok()) else {
            continue;
        };
        if (1..=64).contains(&name.len())
            && name
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
        {
            names.push(name);
        }
    }
    names.sort_unstable();
    let mut needs_heading = true;
    for name in names {
        let guide = relative.join(&name).join("SKILL.md");
        if org_platform::fs::open_regular_beneath(Path::new("/"), &guide).is_err() {
            continue;
        }
        if needs_heading {
            write!(
                instructions,
                "\n\nRepository skill guides in {} (read applicable guides with sandboxed file tools):\n",
                directory.display()
            ).expect("write to string");
            needs_heading = false;
        }
        writeln!(instructions, "- {name}/SKILL.md").expect("write to string");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_lists_existing_guides_and_skips_links_without_importing_contents() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let skills = root.join(".agents/skills");
        let guide = skills.join("example-skill");
        std::fs::create_dir_all(&guide).unwrap();
        std::fs::write(guide.join("SKILL.md"), "repo-authored sentinel").unwrap();
        org_platform::fs::create_symlink(&guide, &skills.join("linked-dir")).unwrap();
        let linked_file = skills.join("linked-file");
        std::fs::create_dir(&linked_file).unwrap();
        org_platform::fs::create_symlink(&guide.join("SKILL.md"), &linked_file.join("SKILL.md"))
            .unwrap();

        let mut instructions = String::new();
        append_catalog(&mut instructions, &root);
        assert!(instructions.contains(&skills.display().to_string()));
        assert!(instructions.contains("example-skill/SKILL.md"));
        assert!(!instructions.contains("linked-dir"));
        assert!(!instructions.contains("linked-file"));
        assert!(!instructions.contains("repo-authored sentinel"));
    }
}
