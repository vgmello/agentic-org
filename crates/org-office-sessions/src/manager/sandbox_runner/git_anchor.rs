//! Prepare an empty filesystem guard target for a new private agent home.

use std::ffi::OsStr;
use std::io;
use std::path::Path;

use org_platform::fs::{effective_uid, OwnerOnlyDir};
use org_proto::{ApiError, ErrorCode};

use super::super::next_entropy_hex;

pub(super) fn prepare(
    managed_home: &Path,
    workspace: &Path,
    runtime_dir: &Path,
) -> Result<(), ApiError> {
    let managed = managed_home.canonicalize().map_err(anchor_error)?;
    if managed != workspace {
        return Ok(());
    }

    let uid = effective_uid().map_err(anchor_error)?;
    let home = OwnerOnlyDir::open(&managed, uid).map_err(anchor_error)?;
    let target = OsStr::new(".git");
    match managed.join(target).symlink_metadata() {
        Ok(_) => return Ok(()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => return Err(anchor_error(err)),
    }

    let runtime = OwnerOnlyDir::open(runtime_dir, uid).map_err(anchor_error)?;
    let name = format!(".git-guard-{}", next_entropy_hex(12)?);
    let stage = StagedAnchor::create(&runtime, OsStr::new(&name), uid).map_err(anchor_error)?;
    match stage.publish(&home, target) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        Err(err) => Err(anchor_error(err)),
    }
}

fn anchor_error(_: io::Error) -> ApiError {
    ApiError::new(
        ErrorCode::Unavailable,
        "could not prepare the private workspace Git guard",
    )
}

struct StagedAnchor<'a> {
    parent: &'a OwnerOnlyDir,
    name: &'a OsStr,
    directory: OwnerOnlyDir,
    published: bool,
}

impl<'a> StagedAnchor<'a> {
    fn create(parent: &'a OwnerOnlyDir, name: &'a OsStr, uid: u32) -> io::Result<Self> {
        let directory = parent.create_child_noreplace(name, uid)?;
        let stage = Self {
            parent,
            name,
            directory,
            published: false,
        };
        stage
            .directory
            .create_child_noreplace(OsStr::new("hooks"), uid)?;
        Ok(stage)
    }

    fn publish(mut self, destination: &OwnerOnlyDir, name: &OsStr) -> io::Result<()> {
        self.parent
            .rename_child_noreplace(self.name, destination, name)?;
        self.published = true;
        Ok(())
    }
}

impl Drop for StagedAnchor<'_> {
    fn drop(&mut self) {
        if !self.published {
            let _ = self.directory.remove_empty_child(OsStr::new("hooks"));
            let _ = self.parent.remove_empty_child(self.name);
        }
    }
}

#[cfg(test)]
mod tests {
    use org_platform::fs::create_owner_only_dir;

    use super::*;

    #[test]
    fn only_the_absent_target_in_a_managed_home_is_prepared() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        let managed = root.join("managed");
        let external = root.join("external");
        let runtime = root.join("runtime");
        for path in [&managed, &external, &runtime] {
            create_owner_only_dir(path).unwrap();
        }

        prepare(&managed, &external, &runtime).unwrap();
        assert!(!external.join(".git").exists());
        prepare(&managed, &managed, &runtime).unwrap();
        let hooks = managed.join(".git/hooks");
        assert!(hooks.is_dir());
        assert!(std::fs::read_dir(&hooks).unwrap().next().is_none());
        assert!(std::fs::read_dir(&runtime).unwrap().next().is_none());

        std::fs::remove_dir(&hooks).unwrap();
        std::fs::write(managed.join(".git/config"), b"existing fixture").unwrap();
        prepare(&managed, &managed, &runtime).unwrap();
        assert!(!hooks.exists());
        assert_eq!(
            std::fs::read(managed.join(".git/config")).unwrap(),
            b"existing fixture"
        );
    }

    #[test]
    fn exclusive_publication_refuses_replacement_and_traversal() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        let source = root.join("staging");
        let home = root.join("managed");
        for path in [&source, &home] {
            create_owner_only_dir(path).unwrap();
        }
        let uid = effective_uid().unwrap();
        let held_source = OwnerOnlyDir::open(&source, uid).unwrap();
        let held_home = OwnerOnlyDir::open(&home, uid).unwrap();
        let target = OsStr::new(".git");
        let stage = OsStr::new("anchor");
        let anchor = StagedAnchor::create(&held_source, stage, uid).unwrap();
        std::fs::write(home.join(target), b"existing Git pointer").unwrap();
        assert_eq!(
            anchor.publish(&held_home, target).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert!(std::fs::read_dir(&source).unwrap().next().is_none());
        let _anchor = StagedAnchor::create(&held_source, stage, uid).unwrap();
        assert_eq!(
            held_source
                .rename_child_noreplace(stage, &held_home, OsStr::new("../unrelated"))
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(
            std::fs::read(home.join(target)).unwrap(),
            b"existing Git pointer"
        );
    }
}
