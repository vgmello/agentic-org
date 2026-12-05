//! Tests of the contract that need a real adapter (macOS or GNU/Linux).

use std::ffi::CString;
use std::fs::{self, File};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use super::testing::full_sync_counts;
use super::{
    check_instance_root, device_and_inode, full_sync, rename_noreplace, rename_noreplace_at,
    require_disk, set_errno, set_owner_only_dir,
};

fn c_path(path: &Path) -> CString {
    CString::new(path.as_os_str().as_bytes()).unwrap()
}

#[test]
fn a_full_sync_counts_each_step_that_succeeded() {
    let directory = tempfile::tempdir().unwrap();
    let file = File::create(directory.path().join("file")).unwrap();
    let before = full_sync_counts();
    full_sync(&file).unwrap();
    full_sync(&file).unwrap();
    let after = full_sync_counts();
    assert_eq!(after.fsync - before.fsync, 2);
    // A device flush follows every fsync, or the system has none.
    let device = after.device_flush - before.device_flush;
    assert!(device == 0 || device == 2, "{device}");
}

/// The fixed fact a consumer's test relies on is what a real flush does here: each
/// `full_sync` adds exactly that many device flushes, and one `fsync`.
#[test]
fn the_device_flush_fact_is_what_one_full_sync_counts() {
    let directory = tempfile::tempdir().unwrap();
    let file = std::fs::File::create(directory.path().join("file")).unwrap();
    let per_sync = super::testing::device_flushes_per_full_sync().unwrap();
    assert!(per_sync <= 1);
    for _ in 0..3 {
        let before = full_sync_counts();
        full_sync(&file).unwrap();
        let after = full_sync_counts();
        assert_eq!(after.fsync - before.fsync, 1);
        assert_eq!(after.device_flush - before.device_flush, per_sync);
    }
}

#[test]
fn a_full_sync_that_fails_is_an_error_and_counts_nothing() {
    // A pipe cannot be flushed.
    let (reader, _writer) = io::pipe().unwrap();
    let file = File::from(std::os::fd::OwnedFd::from(reader));
    let before = full_sync_counts();
    assert!(full_sync(&file).is_err());
    assert_eq!(full_sync_counts(), before);
}

#[test]
fn a_rename_by_descriptor_moves_a_new_name_and_never_replaces_an_existing_one() {
    let directory = tempfile::tempdir().unwrap();
    let other = directory.path().join("other");
    fs::create_dir(&other).unwrap();
    fs::write(directory.path().join("staged"), b"new").unwrap();
    let from = File::open(directory.path()).unwrap();
    let to = File::open(&other).unwrap();
    rename_noreplace_at(&from, c"staged", &to, c"placed").unwrap();
    assert_eq!(fs::read(other.join("placed")).unwrap(), b"new");
    assert!(!directory.path().join("staged").exists());

    fs::write(directory.path().join("second"), b"second").unwrap();
    let error = rename_noreplace_at(&from, c"second", &to, c"placed").unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
    assert_eq!(fs::read(other.join("placed")).unwrap(), b"new");
    assert_eq!(
        fs::read(directory.path().join("second")).unwrap(),
        b"second"
    );

    let error = rename_noreplace_at(&from, c"missing", &to, c"fresh").unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::NotFound);
    assert!(!other.join("fresh").exists());
}

#[test]
fn a_rename_by_path_moves_a_new_name_and_never_replaces_an_existing_one() {
    let directory = tempfile::tempdir().unwrap();
    let (staged, placed) = (
        directory.path().join("staged"),
        directory.path().join("placed"),
    );
    fs::write(&staged, b"new").unwrap();
    rename_noreplace(&c_path(&staged), &c_path(&placed)).unwrap();
    assert_eq!(fs::read(&placed).unwrap(), b"new");
    assert!(!staged.exists());

    fs::write(&staged, b"second").unwrap();
    let error = rename_noreplace(&c_path(&staged), &c_path(&placed)).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
    assert_eq!(fs::read(&placed).unwrap(), b"new");
    assert_eq!(fs::read(&staged).unwrap(), b"second");
}

#[test]
fn errno_is_set_for_this_thread() {
    set_errno(libc::ENOENT).unwrap();
    assert_eq!(
        io::Error::last_os_error().raw_os_error(),
        Some(libc::ENOENT)
    );
    set_errno(0).unwrap();
    assert_eq!(io::Error::last_os_error().raw_os_error(), Some(0));
}

#[test]
fn a_stat_identity_is_the_one_std_reports() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("file");
    fs::write(&path, b"x").unwrap();
    let held = File::open(directory.path()).unwrap();
    let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
    // SAFETY: a live directory descriptor, a NUL-terminated name and writable output.
    let rc = unsafe {
        libc::fstatat(
            held.as_raw_fd(),
            c"file".as_ptr(),
            stat.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    };
    assert_eq!(rc, 0);
    // SAFETY: fstatat initialized the output.
    let stat = unsafe { stat.assume_init() };
    let metadata = fs::symlink_metadata(&path).unwrap();
    assert_eq!(
        device_and_inode(&stat).unwrap(),
        (metadata.dev(), metadata.ino())
    );
}

#[test]
fn a_directory_that_is_not_a_root_is_only_checked_for_case_folding() {
    // The system's temporary directory may be a memory filesystem, which no root may
    // be on; as an ancestor it passes unless it folds case.
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().canonicalize().unwrap();
    check_instance_root(&File::open(&path).unwrap(), &path, false).unwrap();
}

#[test]
fn a_directory_on_disk_passes_the_disk_check() {
    let base = crate::dirs::testing::disk_backed_temp().unwrap();
    fs::create_dir_all(&base).unwrap();
    let directory = tempfile::tempdir_in(&base).unwrap();
    let path = directory.path().canonicalize().unwrap();
    require_disk(&File::open(&path).unwrap(), &path).unwrap();
}

#[test]
fn owner_only_dir_tightens_mode_to_0700() {
    use std::os::unix::fs::PermissionsExt;
    let directory = tempfile::tempdir().unwrap();
    let child = directory.path().join("private");
    fs::create_dir(&child).unwrap();
    fs::set_permissions(&child, fs::Permissions::from_mode(0o755)).unwrap();
    set_owner_only_dir(&child).unwrap();
    let mode = fs::symlink_metadata(&child).unwrap().mode() & 0o7777;
    assert_eq!(mode, 0o700);

    // Special bits are cleared and a trailing `/` or `/.` still names the real directory.
    fs::set_permissions(&child, fs::Permissions::from_mode(0o2775)).unwrap();
    set_owner_only_dir(&directory.path().join("private/.")).unwrap();
    assert_eq!(fs::symlink_metadata(&child).unwrap().mode() & 0o7777, 0o700);
}

#[test]
fn owner_only_dir_refuses_symlinks_without_touching_their_target() {
    use std::os::unix::fs::PermissionsExt;
    let directory = tempfile::tempdir().unwrap();
    let target = directory.path().join("victim");
    fs::create_dir(&target).unwrap();
    fs::set_permissions(&target, fs::Permissions::from_mode(0o755)).unwrap();
    let link = directory.path().join("link");
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let dangling = directory.path().join("dangling");
    std::os::unix::fs::symlink(directory.path().join("missing"), &dangling).unwrap();
    let looping = directory.path().join("loop");
    std::os::unix::fs::symlink(&looping, &looping).unwrap();

    // `lstat("link/")` would resolve the link; the trailing slash must not let it through.
    let link_slash = {
        let mut raw = link.as_os_str().to_owned();
        raw.push("/");
        std::path::PathBuf::from(raw)
    };
    for refused in [&link, &link_slash, &link.join("."), &dangling, &looping] {
        assert!(
            set_owner_only_dir(refused).is_err(),
            "{} must be refused",
            refused.display()
        );
    }
    assert_eq!(
        fs::symlink_metadata(&target).unwrap().mode() & 0o7777,
        0o755,
        "the symlink target's mode must never change"
    );
}

#[test]
fn owner_only_dir_refuses_files_fifos_and_missing_paths() {
    use std::os::unix::fs::PermissionsExt;
    let directory = tempfile::tempdir().unwrap();
    let file = directory.path().join("file");
    fs::write(&file, b"x").unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
    let fifo = directory.path().join("fifo");
    let c_fifo = c_path(&fifo);
    // SAFETY: `c_fifo` is a NUL-terminated path that outlives the call.
    assert_eq!(unsafe { libc::mkfifo(c_fifo.as_ptr(), 0o644) }, 0);
    let fifo_mode = fs::symlink_metadata(&fifo).unwrap().mode();

    // A FIFO must fail fast (`O_NONBLOCK`) rather than block the open.
    for refused in [&file, &fifo, &directory.path().join("missing")] {
        assert!(
            set_owner_only_dir(refused).is_err(),
            "{}",
            refused.display()
        );
    }
    assert_eq!(fs::symlink_metadata(&file).unwrap().mode() & 0o7777, 0o644);
    assert_eq!(fs::symlink_metadata(&fifo).unwrap().mode(), fifo_mode);
}

#[test]
fn owner_only_dir_refuses_a_directory_owned_by_another_account() {
    if super::effective_uid().unwrap() == 0 {
        // Root owns `/`; never risk tightening it.
        return;
    }
    let root = Path::new("/");
    let before = fs::symlink_metadata(root).unwrap().mode();
    let err = set_owner_only_dir(root).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::PermissionDenied, "{err}");
    assert_eq!(fs::symlink_metadata(root).unwrap().mode(), before);
}

#[test]
fn owner_only_ancestors_and_files_enforce_uid_mode_and_no_symlinks() {
    use std::os::unix::fs::PermissionsExt;
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("office");
    let host_dir = root.join("git-credentials/hosts/github.com");
    super::create_owner_only_dir_all(&host_dir).unwrap();
    let uid = super::effective_uid().unwrap();
    super::verify_owner_only_ancestors(&host_dir, &root, uid).unwrap();

    // Loose intermediate ancestor fails closed.
    let mid = root.join("git-credentials");
    fs::set_permissions(&mid, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(super::verify_owner_only_ancestors(&host_dir, &root, uid).is_err());
    set_owner_only_dir(&mid).unwrap();

    // Wrong UID fails closed.
    assert!(super::verify_owner_only_ancestors(&host_dir, &root, uid.wrapping_add(1)).is_err());

    // Owner-only file write + exec check + symlink refusal.
    let helper = host_dir.join("https-helper");
    super::write_owner_only_file(&helper, b"#!/bin/sh\nexit 0\n").unwrap();
    assert!(super::verify_owner_only_file(&helper, uid, false).is_ok());
    assert!(super::verify_owner_only_file(&helper, uid, true).is_err());
    fs::set_permissions(&helper, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(super::verify_owner_only_file(&helper, uid, true).is_ok());
    fs::set_permissions(&helper, fs::Permissions::from_mode(0o4700)).unwrap();
    assert!(super::verify_owner_only_file(&helper, uid, true).is_err());

    let link = host_dir.join("link-helper");
    super::create_symlink(&helper, &link).unwrap();
    assert!(super::verify_owner_only_file(&link, uid, false).is_err());
    assert!(super::write_owner_only_file(&link, b"nope").is_err());
    assert!(super::open_nofollow_ro(&link).is_err());

    // `write_owner_only_file` tightens looser existing permissions to 0600, and `open_nofollow_ro`
    // opens regular files without blocking or following symlinks.
    let secret = host_dir.join("token");
    fs::write(&secret, b"old").unwrap();
    fs::set_permissions(&secret, fs::Permissions::from_mode(0o644)).unwrap();
    super::write_owner_only_file(&secret, b"fresh").unwrap();
    assert_eq!(
        fs::symlink_metadata(&secret).unwrap().mode() & 0o7777,
        0o600
    );
    assert!(super::open_nofollow_ro(&secret).is_ok());
    assert!(super::open_nofollow_ro(&host_dir).is_err());

    // `write_owner_read_only_file` creates a fresh 0400 file and refuses overwrites/symlinks.
    let staged = host_dir.join("staged.png");
    super::write_owner_read_only_file(&staged, b"image-bytes").unwrap();
    assert_eq!(
        fs::symlink_metadata(&staged).unwrap().mode() & 0o7777,
        0o400
    );
    assert_eq!(fs::read(&staged).unwrap(), b"image-bytes");
    assert_eq!(
        super::write_owner_read_only_file(&staged, b"overwrite")
            .unwrap_err()
            .kind(),
        io::ErrorKind::AlreadyExists
    );
    let ro_link = host_dir.join("staged-link.png");
    super::create_symlink(&staged, &ro_link).unwrap();
    assert!(super::write_owner_read_only_file(&ro_link, b"nope").is_err());

    // `..` traversal outside `stop_at`, mismatched `stop_at`, and trailing `/` or `/.` on
    // symlinked directories MUST all fail closed (`TASK-167`, `TASK-168`).
    let outside = directory.path().join("outside-0700");
    super::create_owner_only_dir_all(&outside).unwrap();
    let escape = host_dir.join("../../../../outside-0700");
    assert!(super::verify_owner_only_ancestors(&escape, &root, uid).is_err());
    assert!(super::verify_owner_only_ancestors(&host_dir, &outside, uid).is_err());
    let dir_link = root.join("dir-link");
    super::create_symlink(&outside, &dir_link).unwrap();
    let dir_link_slash = std::path::PathBuf::from(format!("{}/", dir_link.display()));
    let dir_link_dot = std::path::PathBuf::from(format!("{}/.", dir_link.display()));
    for evasive in [&dir_link, &dir_link_slash, &dir_link_dot] {
        assert!(super::verify_owner_only_dir(evasive, uid).is_err());
        assert!(super::verify_owner_only_ancestors(evasive, &root, uid).is_err());
        assert!(super::create_owner_only_dir_all(evasive).is_err());
    }
}

mod owner_only_dir {
    use std::ffi::OsStr;
    use std::fs;
    use std::io;
    use std::os::unix::fs::PermissionsExt;

    use super::super::{effective_uid, OwnerOnlyDir, SymlinkOutcome};

    fn owner_only(path: &std::path::Path) {
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }

    #[test]
    fn opening_refuses_a_symlink_a_foreign_mode_and_a_foreign_owner() {
        let uid = effective_uid().unwrap();
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home");
        fs::create_dir(&home).unwrap();
        owner_only(&home);
        OwnerOnlyDir::open(&home, uid).expect("a real owner-only directory opens");

        let link = root.path().join("link");
        std::os::unix::fs::symlink(&home, &link).unwrap();
        assert!(
            OwnerOnlyDir::open(&link, uid).is_err(),
            "a symlink is refused"
        );

        fs::set_permissions(&home, fs::Permissions::from_mode(0o755)).unwrap();
        let wide = OwnerOnlyDir::open(&home, uid).unwrap_err();
        assert_eq!(wide.kind(), io::ErrorKind::PermissionDenied);
        owner_only(&home);
        let foreign = OwnerOnlyDir::open(&home, uid.wrapping_add(1)).unwrap_err();
        assert_eq!(foreign.kind(), io::ErrorKind::PermissionDenied);
    }

    #[test]
    fn a_child_is_created_owner_only_and_a_symlinked_child_is_never_followed() {
        let uid = effective_uid().unwrap();
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home");
        fs::create_dir(&home).unwrap();
        owner_only(&home);
        let dir = OwnerOnlyDir::open(&home, uid).unwrap();
        dir.open_or_create_child(OsStr::new(".cargo"), uid).unwrap();
        let mode = fs::metadata(home.join(".cargo"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o7777 & !0o700, 0, "created owner-only: {mode:o}");
        dir.open_or_create_child(OsStr::new(".cargo"), uid)
            .expect("an existing owner-only child reopens");
        fs::set_permissions(home.join(".cargo"), fs::Permissions::from_mode(0o755)).unwrap();
        dir.open_or_create_child(OsStr::new(".cargo"), uid)
            .expect("a widened child of the same account is tightened, not refused");
        let mode = fs::metadata(home.join(".cargo"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(
            mode & 0o7777,
            0o700,
            "tightened through the descriptor: {mode:o}"
        );

        let outside = root.path().join("outside");
        fs::create_dir(&outside).unwrap();
        owner_only(&outside);
        fs::remove_dir(home.join(".cargo")).unwrap();
        std::os::unix::fs::symlink(&outside, home.join(".cargo")).unwrap();
        assert!(
            dir.open_or_create_child(OsStr::new(".cargo"), uid).is_err(),
            "a symlinked child is refused rather than followed"
        );
        for bad in ["", ".", "..", "a/b"] {
            let err = dir.open_or_create_child(OsStr::new(bad), uid).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::InvalidInput, "{bad:?}");
        }
    }

    #[test]
    fn symlinks_are_created_kept_replaced_and_other_entries_are_left_alone() {
        let uid = effective_uid().unwrap();
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home");
        fs::create_dir(&home).unwrap();
        owner_only(&home);
        let target_a = root.path().join("a");
        let target_b = root.path().join("b");
        fs::create_dir(&target_a).unwrap();
        fs::create_dir(&target_b).unwrap();
        let dir = OwnerOnlyDir::open(&home, uid).unwrap();
        let name = OsStr::new("registry");

        assert_eq!(
            dir.ensure_symlink(name, &target_a).unwrap(),
            SymlinkOutcome::Created
        );
        assert_eq!(
            dir.ensure_symlink(name, &target_a).unwrap(),
            SymlinkOutcome::AlreadyLinked
        );
        assert_eq!(
            dir.ensure_symlink(name, &target_b).unwrap(),
            SymlinkOutcome::Created
        );
        assert_eq!(fs::read_link(home.join("registry")).unwrap(), target_b);

        fs::create_dir(home.join("git")).unwrap();
        assert_eq!(
            dir.ensure_symlink(OsStr::new("git"), &target_a).unwrap(),
            SymlinkOutcome::RealDirectory
        );
        fs::write(home.join("file"), b"x").unwrap();
        let err = dir
            .ensure_symlink(OsStr::new("file"), &target_a)
            .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(home.join("file")).unwrap(), b"x");

        assert!(dir.remove_symlink(name).unwrap());
        assert!(!dir.remove_symlink(name).unwrap(), "already gone");
        assert!(!dir.remove_symlink(OsStr::new("git")).unwrap());
        assert!(
            home.join("git").is_dir(),
            "a real directory is never removed"
        );
    }

    #[test]
    fn atomic_read_only_file_at_and_read_only_dir_tighten_and_cleanup_temps() {
        let uid = effective_uid().unwrap();
        let root = tempfile::tempdir().unwrap();
        let att_root = root.path().join("attachments");
        super::super::create_owner_only_dir_all(&att_root).unwrap();
        let root_dir = OwnerOnlyDir::open(&att_root, uid).unwrap();
        let turn_dir = root_dir
            .open_or_create_child(OsStr::new("turn-1"), uid)
            .unwrap();

        super::super::write_owner_read_only_file_at(
            &turn_dir,
            OsStr::new("att-1.png"),
            b"png-bytes",
        )
        .unwrap();
        let staged = att_root.join("turn-1").join("att-1.png");
        assert_eq!(
            fs::symlink_metadata(&staged).unwrap().permissions().mode() & 0o7777,
            0o400
        );
        assert_eq!(fs::read(&staged).unwrap(), b"png-bytes");

        // Existing file or symlink is refused without leaking any `.ro-tmp-*` files.
        assert_eq!(
            turn_dir
                .write_read_only_file(OsStr::new("att-1.png"), b"overwrite")
                .unwrap_err()
                .kind(),
            io::ErrorKind::AlreadyExists
        );
        std::os::unix::fs::symlink(&staged, att_root.join("turn-1").join("sym.png")).unwrap();
        assert_eq!(
            turn_dir
                .write_read_only_file(OsStr::new("sym.png"), b"via-link")
                .unwrap_err()
                .kind(),
            io::ErrorKind::AlreadyExists
        );
        let leftovers: Vec<String> = fs::read_dir(att_root.join("turn-1"))
            .unwrap()
            .flatten()
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|n| n.starts_with(".ro-tmp-"))
            .collect();
        assert!(
            leftovers.is_empty(),
            "failed atomic writes must unlink temp files: {leftovers:?}"
        );

        // Tighten turn dir to `0500`, verify `open_child` sees it and writes are refused,
        // then restore `0700` via `set_owner_only_dir`.
        let reopened = root_dir.open_child(OsStr::new("turn-1"), uid).unwrap();
        reopened.set_read_only().unwrap();
        assert_eq!(
            fs::symlink_metadata(att_root.join("turn-1"))
                .unwrap()
                .permissions()
                .mode()
                & 0o7777,
            0o500
        );
        assert!(reopened
            .write_read_only_file(OsStr::new("blocked.txt"), b"x")
            .is_err());
        super::super::set_owner_only_dir(&att_root.join("turn-1")).unwrap();
        assert_eq!(
            fs::symlink_metadata(att_root.join("turn-1"))
                .unwrap()
                .permissions()
                .mode()
                & 0o7777,
            0o700
        );
    }
}

#[test]
fn regular_beneath_reads_and_writes_regular_files_and_refuses_symlinks_fifos_and_traversal() {
    use std::io::Read as _;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("root");
    let outside = temp.path().join("outside");
    fs::create_dir_all(root.join("sub")).unwrap();
    fs::create_dir_all(&outside).unwrap();
    let root = root.canonicalize().unwrap();
    let outside = outside.canonicalize().unwrap();

    // Regular write and read beneath root succeed.
    super::write_regular_beneath(&root, Path::new("sub/ok.txt"), b"hello").unwrap();
    let mut got = Vec::new();
    super::open_regular_beneath(&root, Path::new("sub/ok.txt"))
        .unwrap()
        .read_to_end(&mut got)
        .unwrap();
    assert_eq!(got, b"hello");

    // Parent directory symlink escape is refused on both read and write.
    fs::write(outside.join("secret.txt"), b"secret").unwrap();
    std::os::unix::fs::symlink(&outside, root.join("dir_link")).unwrap();
    assert!(super::open_regular_beneath(&root, Path::new("dir_link/secret.txt")).is_err());
    assert!(super::write_regular_beneath(&root, Path::new("dir_link/out.txt"), b"x").is_err());

    // Leaf symlink is refused on both read and write, leaving target untouched.
    std::os::unix::fs::symlink(outside.join("secret.txt"), root.join("leaf_link")).unwrap();
    assert!(super::open_regular_beneath(&root, Path::new("leaf_link")).is_err());
    assert!(super::write_regular_beneath(&root, Path::new("leaf_link"), b"overwrite").is_err());
    assert_eq!(fs::read(outside.join("secret.txt")).unwrap(), b"secret");

    // FIFO fails fast without blocking, directory and traversal segments are refused.
    let fifo = root.join("pipe");
    let c_fifo = c_path(&fifo);
    // SAFETY: `c_fifo` is a live NUL-terminated path.
    assert_eq!(unsafe { libc::mkfifo(c_fifo.as_ptr(), 0o600) }, 0);
    assert!(super::open_regular_beneath(&root, Path::new("pipe")).is_err());
    assert!(super::write_regular_beneath(&root, Path::new("pipe"), b"x").is_err());
    assert!(super::open_regular_beneath(&root, Path::new("sub")).is_err());
    assert!(super::open_regular_beneath(&root, Path::new("sub/../sub/ok.txt")).is_err());
    assert!(super::open_regular_beneath(&root, Path::new("sub/ok.txt/")).is_err());
    assert!(super::write_regular_beneath(&root, Path::new("../outside/x"), b"x").is_err());

    // Symlinked root itself is refused (`O_NOFOLLOW` on `walk_beneath`'s root open).
    let root_link = temp.path().join("root_link");
    std::os::unix::fs::symlink(&root, &root_link).unwrap();
    assert!(super::open_regular_beneath(&root_link, Path::new("sub/ok.txt")).is_err());
    assert!(super::write_regular_beneath(&root_link, Path::new("sub/new.txt"), b"x").is_err());
    assert!(super::remove_regular_beneath(&root_link, Path::new("sub/ok.txt")).is_err());

    // `remove_regular_beneath` refuses symlinks, FIFOs, dirs, and traversal, and removes regular files.
    assert!(super::remove_regular_beneath(&root, Path::new("dir_link/secret.txt")).is_err());
    assert!(super::remove_regular_beneath(&root, Path::new("leaf_link")).is_err());
    assert!(super::remove_regular_beneath(&root, Path::new("pipe")).is_err());
    assert!(super::remove_regular_beneath(&root, Path::new("sub")).is_err());
    assert!(super::remove_regular_beneath(&root, Path::new("../outside/secret.txt")).is_err());
    assert_eq!(fs::read(outside.join("secret.txt")).unwrap(), b"secret");
    assert!(super::remove_regular_beneath(&root, Path::new("sub/ok.txt")).unwrap());
    assert!(!super::remove_regular_beneath(&root, Path::new("sub/ok.txt")).unwrap());
    assert!(!super::remove_regular_beneath(&root, Path::new("missing/none.txt")).unwrap());
}

fn temp_entries_in(dir: &Path) -> Vec<String> {
    fs::read_dir(dir)
        .unwrap()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            name.starts_with(".org-tmp.").then_some(name)
        })
        .collect()
}

#[test]
fn write_regular_beneath_is_atomic_tightens_0644_to_0600_and_never_leaks_temp_files() {
    use std::os::unix::fs::PermissionsExt;

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("root");
    let outside = temp.path().join("outside");
    fs::create_dir_all(root.join("sub")).unwrap();
    fs::create_dir_all(&outside).unwrap();
    let root = root.canonicalize().unwrap();
    let outside = outside.canonicalize().unwrap();

    // 1. Fresh write creates a 0600 regular file, syncs both temp file and parent dir, and leaves zero temp files behind.
    let sync_before = full_sync_counts();
    super::write_regular_beneath(&root, Path::new("fresh.txt"), b"fresh-bytes").unwrap();
    let sync_after = full_sync_counts();
    assert_eq!(
        sync_after.fsync - sync_before.fsync,
        2,
        "write_regular_beneath must sync temp file before rename and parent dir after rename"
    );
    let fresh = root.join("fresh.txt");
    assert_eq!(fs::read(&fresh).unwrap(), b"fresh-bytes");
    assert_eq!(fs::symlink_metadata(&fresh).unwrap().mode() & 0o7777, 0o600);
    assert!(temp_entries_in(&root).is_empty());

    // 2. Overwriting a pre-existing 0644 file atomically replaces bytes AND tightens mode to 0600.
    let existing = root.join("existing.txt");
    fs::write(&existing, b"old-content").unwrap();
    fs::set_permissions(&existing, fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(
        fs::symlink_metadata(&existing).unwrap().mode() & 0o7777,
        0o644
    );
    super::write_regular_beneath(&root, Path::new("existing.txt"), b"new-secret").unwrap();
    assert_eq!(fs::read(&existing).unwrap(), b"new-secret");
    assert_eq!(
        fs::symlink_metadata(&existing).unwrap().mode() & 0o7777,
        0o600
    );
    assert!(temp_entries_in(&root).is_empty());

    // 3. Refusal of symlink, directory, and FIFO leaves targets untouched and leaks zero temp files.
    let victim = outside.join("victim.txt");
    fs::write(&victim, b"untouched").unwrap();
    let sym = root.join("sym.txt");
    std::os::unix::fs::symlink(&victim, &sym).unwrap();
    let sym_err = super::write_regular_beneath(&root, Path::new("sym.txt"), b"pwn").unwrap_err();
    assert_eq!(sym_err.raw_os_error(), Some(libc::ELOOP));
    assert_eq!(fs::read(&victim).unwrap(), b"untouched");
    assert!(fs::symlink_metadata(&sym).unwrap().file_type().is_symlink());
    assert!(temp_entries_in(&root).is_empty());

    fs::write(root.join("sub/keep.txt"), b"keep").unwrap();
    let dir_err = super::write_regular_beneath(&root, Path::new("sub"), b"pwn").unwrap_err();
    assert_eq!(dir_err.kind(), io::ErrorKind::InvalidInput);
    assert_eq!(fs::read(root.join("sub/keep.txt")).unwrap(), b"keep");
    assert!(temp_entries_in(&root).is_empty());

    let fifo = root.join("fifo");
    let c_fifo = c_path(&fifo);
    // SAFETY: `c_fifo` is a live NUL-terminated path.
    assert_eq!(unsafe { libc::mkfifo(c_fifo.as_ptr(), 0o644) }, 0);
    let fifo_err = super::write_regular_beneath(&root, Path::new("fifo"), b"pwn").unwrap_err();
    assert_eq!(fifo_err.kind(), io::ErrorKind::InvalidInput);
    assert!(std::os::unix::fs::FileTypeExt::is_fifo(
        &fs::symlink_metadata(&fifo).unwrap().file_type()
    ));
    assert!(temp_entries_in(&root).is_empty());

    // 4. Direct publish-failure paths (`rename_noreplace_at` EEXIST, directory/symlink swap before
    //    `renameat`) trigger RAII temp-file unlink and leave zero `.org-tmp.*` files behind.
    let dir_fd = File::open(&root).unwrap();
    let err =
        super::beneath::stage_and_publish_at(&dir_fd, c"existing.txt", b"race", false).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
    assert_eq!(fs::read(&existing).unwrap(), b"new-secret");
    assert!(temp_entries_in(&root).is_empty());

    let err = super::beneath::stage_and_publish_at(&dir_fd, c"sub", b"race", true).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
    assert!(temp_entries_in(&root).is_empty());

    let err = super::beneath::stage_and_publish_at(&dir_fd, c"sym.txt", b"race", true).unwrap_err();
    assert_eq!(err.raw_os_error(), Some(libc::ELOOP));
    assert_eq!(fs::read(&victim).unwrap(), b"untouched");
    assert!(temp_entries_in(&root).is_empty());

    // 5. Read-only directory fails cleanly without corrupting an existing file or leaking temp files.
    if super::effective_uid().unwrap() != 0 {
        let ro_dir = root.join("ro");
        fs::create_dir(&ro_dir).unwrap();
        let ro_file = ro_dir.join("keep.txt");
        fs::write(&ro_file, b"original").unwrap();
        fs::set_permissions(&ro_file, fs::Permissions::from_mode(0o644)).unwrap();
        fs::set_permissions(&ro_dir, fs::Permissions::from_mode(0o500)).unwrap();
        let res = super::write_regular_beneath(&root, Path::new("ro/keep.txt"), b"overwrite");
        fs::set_permissions(&ro_dir, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(res.is_err());
        assert_eq!(fs::read(&ro_file).unwrap(), b"original");
        assert!(temp_entries_in(&ro_dir).is_empty());
    }
}

#[test]
fn safe_executable_validation_enforces_exec_bits_blocks_setuid_setgid_and_rejects_bad_paths() {
    use std::os::unix::fs::PermissionsExt;

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let bin_dir = root.join("bin");
    fs::create_dir_all(&bin_dir).unwrap();

    // Valid 0755 executable and symlink pointing to it are accepted.
    let good = bin_dir.join("good-cli");
    fs::write(&good, b"#!/bin/sh\n").unwrap();
    fs::set_permissions(&good, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(super::is_safe_executable_file(&good));
    assert_eq!(
        super::resolve_safe_executable_file(&good),
        Some(good.clone())
    );
    let good_link = bin_dir.join("good-link");
    std::os::unix::fs::symlink(&good, &good_link).unwrap();
    assert!(super::is_safe_executable_file(&good_link));
    assert_eq!(
        super::resolve_safe_executable_file(&good_link),
        Some(good.clone())
    );

    // Non-executable regular file (0644), directory, broken symlink, symlink loop, FIFO, missing.
    let non_exec = bin_dir.join("non-exec");
    fs::write(&non_exec, b"#!/bin/sh\n").unwrap();
    fs::set_permissions(&non_exec, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(!super::is_safe_executable_file(&non_exec));

    let subdir = bin_dir.join("subdir");
    fs::create_dir(&subdir).unwrap();
    assert!(!super::is_safe_executable_file(&subdir));

    let broken = bin_dir.join("broken");
    std::os::unix::fs::symlink(bin_dir.join("does-not-exist"), &broken).unwrap();
    assert!(!super::is_safe_executable_file(&broken));

    let looping = bin_dir.join("loop");
    std::os::unix::fs::symlink(&looping, &looping).unwrap();
    assert!(!super::is_safe_executable_file(&looping));

    let fifo = bin_dir.join("fifo");
    let c_fifo = c_path(&fifo);
    // SAFETY: `c_fifo` is a live NUL-terminated path.
    assert_eq!(unsafe { libc::mkfifo(c_fifo.as_ptr(), 0o755) }, 0);
    assert!(!super::is_safe_executable_file(&fifo));
    assert!(!super::is_safe_executable_file(Path::new("")));
    assert!(!super::is_safe_executable_file(&bin_dir.join("missing")));

    // Setuid (04755) and setgid (02755) executables must be rejected.
    let suid = bin_dir.join("suid-cli");
    fs::write(&suid, b"#!/bin/sh\n").unwrap();
    fs::set_permissions(&suid, fs::Permissions::from_mode(0o4755)).unwrap();
    if (fs::metadata(&suid).unwrap().permissions().mode() & 0o4000) != 0 {
        assert!(!super::is_safe_executable_file(&suid));
    }
    let sgid = bin_dir.join("sgid-cli");
    fs::write(&sgid, b"#!/bin/sh\n").unwrap();
    fs::set_permissions(&sgid, fs::Permissions::from_mode(0o2755)).unwrap();
    if (fs::metadata(&sgid).unwrap().permissions().mode() & 0o2000) != 0 {
        assert!(!super::is_safe_executable_file(&sgid));
    }

    // `find_safe_executable_in_dirs` rejects traversal/slash/backslash/empty names and skips
    // empty or relative directories (never probing CWD).
    for bad_name in ["", ".", "..", "../good-cli", "a/b", r"a\b", "good\0cli"] {
        assert!(
            super::find_safe_executable_in_dirs(vec![bin_dir.clone()], bad_name).is_none(),
            "bad binary name `{bad_name}` must fail closed"
        );
    }
    assert!(super::find_safe_executable_in_dirs(
        vec![std::path::PathBuf::new(), std::path::PathBuf::from(".")],
        "good-cli"
    )
    .is_none());
    assert_eq!(
        super::find_safe_executable_in_dirs(
            vec![std::path::PathBuf::new(), bin_dir.clone()],
            "good-cli"
        ),
        Some(good)
    );
}

#[test]
fn safe_setuid_root_executable_validation_permits_04755_root_and_rejects_setgid_symlinks_and_writable(
) {
    use std::os::unix::fs::PermissionsExt;

    // Pure metadata policy matrix: permits root regular executable with 04755/0755, rejects
    // setgid (02000), group/world writable (0022), non-root uid, non-executable, and non-files.
    assert!(super::shared::is_safe_setuid_root_file_meta(
        true, 0, 0o104755
    ));
    assert!(super::shared::is_safe_setuid_root_file_meta(
        true, 0, 0o100755
    ));
    assert!(super::shared::is_safe_setuid_root_file_meta(
        true, 0, 0o104751
    ));
    assert!(!super::shared::is_safe_setuid_root_file_meta(
        false, 0, 0o104755
    ));
    assert!(!super::shared::is_safe_setuid_root_file_meta(
        true, 1000, 0o104755
    ));
    assert!(!super::shared::is_safe_setuid_root_file_meta(
        true, 0, 0o102755
    ));
    assert!(!super::shared::is_safe_setuid_root_file_meta(
        true, 0, 0o106755
    ));
    assert!(!super::shared::is_safe_setuid_root_file_meta(
        true, 0, 0o104775
    ));
    assert!(!super::shared::is_safe_setuid_root_file_meta(
        true, 0, 0o104757
    ));
    assert!(!super::shared::is_safe_setuid_root_file_meta(
        true, 0, 0o104644
    ));

    assert!(super::shared::is_safe_root_dir_meta(true, 0, 0o40755));
    assert!(!super::shared::is_safe_root_dir_meta(false, 0, 0o40755));
    assert!(!super::shared::is_safe_root_dir_meta(true, 1000, 0o40755));
    assert!(!super::shared::is_safe_root_dir_meta(true, 0, 0o40775));
    assert!(!super::shared::is_safe_root_dir_meta(true, 0, 0o40777));

    // Traversal names, relative dirs, and non-root tempdirs always fail closed.
    let temp = tempfile::tempdir().unwrap();
    let dir_str = temp.path().to_str().unwrap();
    let local_bin = temp.path().join("pkexec");
    fs::write(&local_bin, b"#!/bin/sh\n").unwrap();
    fs::set_permissions(&local_bin, fs::Permissions::from_mode(0o755)).unwrap();
    if super::effective_uid().unwrap() != 0 {
        assert!(super::find_safe_setuid_root_executable_in_dirs(&[dir_str], "pkexec").is_none());
    }
    for bad in ["", ".", "..", "../passwd", "a/b", r"a\b", "pk\0exec"] {
        assert!(super::find_safe_setuid_root_executable_in_dirs(&["/usr/bin"], bad).is_none());
    }
    assert!(
        super::find_safe_setuid_root_executable_in_dirs(&[".", "/usr/../usr/bin"], "passwd")
            .is_none()
    );

    // Symlink inside a tempdir pointing to a real root binary is refused.
    let link = temp.path().join("passwd-link");
    std::os::unix::fs::symlink("/usr/bin/passwd", &link).unwrap();
    assert!(super::find_safe_setuid_root_executable_in_dirs(&[dir_str], "passwd-link").is_none());

    // Real system setuid-root binary (04755 regular file) is accepted by the setuid-root finder
    // while still rejected by `find_safe_executable_in_dirs`.
    if let Ok(meta) = fs::symlink_metadata("/usr/bin/passwd") {
        let mode = meta.permissions().mode();
        if meta.file_type().is_file()
            && meta.uid() == 0
            && (mode & 0o4000) != 0
            && (mode & 0o2022) == 0
        {
            assert_eq!(
                super::find_safe_setuid_root_executable_in_dirs(&["/usr/bin"], "passwd"),
                Some(std::path::PathBuf::from("/usr/bin/passwd"))
            );
            assert!(super::find_safe_executable_in_dirs(
                vec![std::path::PathBuf::from("/usr/bin")],
                "passwd"
            )
            .is_none());
        }
    }
}

#[test]
fn filesystem_usage_reports_disk_capacity_and_ceiling_percentage() {
    let temp = tempfile::tempdir().unwrap();
    let usage = super::filesystem_usage(temp.path()).expect("statvfs succeeds on tempdir");
    assert!(usage.total_bytes > 0);
    assert!(usage.available_bytes <= usage.total_bytes);
    assert!(usage.used_percent() <= 100);

    let missing = temp.path().join("does-not-exist");
    assert!(super::filesystem_usage(&missing).is_err());

    assert_eq!(
        super::FilesystemUsage {
            total_bytes: 0,
            available_bytes: 0,
        }
        .used_percent(),
        0
    );
    assert_eq!(
        super::FilesystemUsage {
            total_bytes: 1_000,
            available_bytes: 1_000,
        }
        .used_percent(),
        0
    );
    assert_eq!(
        super::FilesystemUsage {
            total_bytes: 1_000,
            available_bytes: 150,
        }
        .used_percent(),
        85
    );
    assert_eq!(
        super::FilesystemUsage {
            total_bytes: 1_000,
            available_bytes: 149,
        }
        .used_percent(),
        86
    );
    assert_eq!(
        super::FilesystemUsage {
            total_bytes: u64::MAX,
            available_bytes: 0,
        }
        .used_percent(),
        100
    );
}

#[test]
fn safe_dir_handle_stages_and_removes_trees_without_following_symlinks_or_blocking_on_fifos() {
    let uid = super::effective_uid().unwrap();
    let temp = tempfile::tempdir().unwrap();
    let decoy = tempfile::tempdir().unwrap();
    let decoy_inc = decoy.path().join("incremental");
    fs::create_dir_all(&decoy_inc).unwrap();
    let sentinel = decoy_inc.join("keep.bin");
    fs::write(&sentinel, b"must survive").unwrap();

    let cache = temp.path().join("cache");
    let target = cache.join("cargo-target");
    fs::create_dir_all(target.join("debug/incremental")).unwrap();
    fs::write(target.join("debug/incremental/a.bin"), vec![1u8; 4096]).unwrap();
    fs::write(target.join("debug/lib.rlib"), vec![2u8; 8192]).unwrap();

    // Intermediate symlink `fake-profile` -> `decoy` (which has an `incremental/` subdir).
    super::create_symlink(decoy.path(), &target.join("fake-profile")).unwrap();

    // Create a real FIFO inside `debug/` to verify `remove_all_entries` unlinks special files
    // without blocking and lets parent `AT_REMOVEDIR` succeed.
    let fifo = target.join("debug/pipe.fifo");
    let fifo_c = std::ffi::CString::new(fifo.as_os_str().as_encoded_bytes()).unwrap();
    // SAFETY: `fifo_c` is a NUL-terminated path for creating a test FIFO inside our tempdir.
    assert_eq!(unsafe { libc::mkfifo(fifo_c.as_ptr(), 0o600) }, 0);

    let cache_dir = super::SafeDirHandle::open(&cache, uid).unwrap();
    let target_dir = cache_dir
        .open_child(std::ffi::OsStr::new("cargo-target"), uid)
        .unwrap();

    let stats = target_dir.measure_tree(None).unwrap();
    assert_eq!(stats.total_bytes, 4096 + 8192);

    // Discover & stage only real `incremental` dirs; symlinked `fake-profile/incremental` MUST NOT be touched.
    let inc_paths = target_dir
        .find_named_subdir_paths(std::ffi::OsStr::new("incremental"), 2, None)
        .unwrap();
    assert_eq!(inc_paths.len(), 1);
    let inc_stage = cache_dir
        .create_private_child(std::ffi::OsStr::new(".stage-inc"), uid)
        .unwrap();
    let staged_inc = target_dir
        .stage_relative_subdirs_into(&inc_paths, &inc_stage)
        .unwrap();
    assert_eq!(staged_inc, 1);
    let freed_inc = inc_stage.remove_all_entries(None).unwrap();
    assert_eq!(freed_inc, 4096);
    cache_dir
        .remove_empty_child_dir(std::ffi::OsStr::new(".stage-inc"))
        .unwrap();
    assert_eq!(fs::read(&sentinel).unwrap(), b"must survive");

    // Stage all remaining entries (including FIFO + symlink) and remove cleanly.
    let all_stage = cache_dir
        .create_private_child(std::ffi::OsStr::new(".stage-all"), uid)
        .unwrap();
    assert!(target_dir.stage_all_entries_into(&all_stage).unwrap() >= 2);
    let freed_all = all_stage.remove_all_entries(None).unwrap();
    assert_eq!(freed_all, 8192);
    cache_dir
        .remove_empty_child_dir(std::ffi::OsStr::new(".stage-all"))
        .unwrap();

    assert!(
        target.is_dir(),
        "cargo-target directory itself stays intact"
    );
    assert!(target_dir.list_entry_names().unwrap().is_empty());
    assert_eq!(
        fs::read(&sentinel).unwrap(),
        b"must survive",
        "intermediate symlink target must remain completely untouched"
    );
}

#[test]
fn safe_dir_handle_handles_wide_sibling_trees_with_bounded_open_fds() {
    let uid = super::effective_uid().unwrap();
    let temp = tempfile::tempdir().unwrap();
    let fp_dir = temp.path().join("debug/.fingerprint");
    fs::create_dir_all(&fp_dir).unwrap();

    // 350 sibling subdirectories exceeds macOS default `RLIMIT_NOFILE` (256), proving `measure_tree`
    // and `remove_all_entries` hold only O(depth) FDs rather than O(breadth).
    let count = 350usize;
    for i in 0..count {
        let sub = fp_dir.join(format!("crate-{i:04}"));
        fs::create_dir(&sub).unwrap();
        fs::write(sub.join("dep-lib"), vec![7u8; 128]).unwrap();
    }

    let root = super::SafeDirHandle::open(temp.path(), uid).unwrap();
    let stats = root.measure_tree(None).unwrap();
    assert_eq!(stats.total_bytes, (count * 128) as u64);

    let freed = root.remove_all_entries(None).unwrap();
    assert_eq!(freed, (count * 128) as u64);
    assert!(
        root.list_entry_names().unwrap().is_empty(),
        "all 350 sibling subdirectories must be removed without EMFILE"
    );
}

#[test]
fn owner_only_dir_remove_regular_file_unlinks_regular_and_refuses_symlinks_and_dirs() {
    let uid = super::effective_uid().unwrap();
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().join("owner");
    super::create_owner_only_dir(&base).unwrap();
    let outside = temp.path().join("outside.txt");
    fs::write(&outside, b"keep-me").unwrap();

    let dir = super::OwnerOnlyDir::open(&base, uid).unwrap();
    assert!(!dir
        .remove_regular_file(std::ffi::OsStr::new("missing"))
        .unwrap());

    fs::write(base.join("secret"), b"token").unwrap();
    assert!(dir
        .remove_regular_file(std::ffi::OsStr::new("secret"))
        .unwrap());
    assert!(!base.join("secret").exists());

    std::os::unix::fs::symlink(&outside, base.join("link")).unwrap();
    let err = dir
        .remove_regular_file(std::ffi::OsStr::new("link"))
        .unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
    assert!(fs::symlink_metadata(base.join("link")).is_ok());
    assert_eq!(fs::read(&outside).unwrap(), b"keep-me");

    fs::create_dir(base.join("subdir")).unwrap();
    let err = dir
        .remove_regular_file(std::ffi::OsStr::new("subdir"))
        .unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
    assert!(base.join("subdir").is_dir());

    assert_eq!(
        dir.remove_regular_file(std::ffi::OsStr::new("../outside.txt"))
            .unwrap_err()
            .kind(),
        io::ErrorKind::InvalidInput
    );
    assert_eq!(fs::read(&outside).unwrap(), b"keep-me");
}
