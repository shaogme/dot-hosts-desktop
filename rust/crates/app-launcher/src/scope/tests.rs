use super::{
    ApplicationsDirectory, DesktopIdentityFile, ScopeArguments, ScopeCoordinator, ScopeIdentity,
    UnitState, IDENTITY_MARKER,
};
use rustix::{
    fs::{flock, FlockOperation},
    process::getuid,
};
use std::{
    env::temp_dir,
    fs::{self, Permissions},
    io::Result,
    os::unix::fs::{symlink, PermissionsExt},
    path::{Path, PathBuf},
    process::id,
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

static NEXT_DIRECTORY: AtomicU64 = AtomicU64::new(0);
static NEXT_SYSTEMCTL: AtomicU64 = AtomicU64::new(0);

struct TemporaryDirectory(PathBuf);

impl TemporaryDirectory {
    fn new() -> Result<Self> {
        let sequence = NEXT_DIRECTORY.fetch_add(1, Ordering::Relaxed);
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("test clock should be after the epoch")
            .as_nanos();
        let path = temp_dir().join(format!("managed-scope-{}-{sequence}-{timestamp}", id()));
        fs::create_dir(&path)?;
        fs::set_permissions(&path, Permissions::from_mode(0o700))?;
        Ok(Self(path))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TemporaryDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn identity() -> ScopeIdentity {
    ScopeIdentity::new(
        "clash-verge",
        "app",
        "0123456789abcdef0123456789abcdef",
        "0123456789abcdef",
    )
    .expect("identity fixture should be valid")
}

fn applications(directory: &TemporaryDirectory) -> ApplicationsDirectory {
    let path = directory.path().join("applications");
    fs::create_dir(&path).expect("create applications directory");
    fs::set_permissions(&path, Permissions::from_mode(0o700))
        .expect("protect applications directory");
    ApplicationsDirectory::open_directory(&path, getuid().as_raw())
        .expect("open applications directory")
}

fn systemctl_script(directory: &TemporaryDirectory, state: &str) -> PathBuf {
    let sequence = NEXT_SYSTEMCTL.fetch_add(1, Ordering::Relaxed);
    let path = directory.path().join(format!("systemctl-{sequence}"));
    fs::write(&path, format!("#!/bin/sh\nprintf '%s\\n' '{state}'\n"))
        .expect("write systemctl fixture");
    fs::set_permissions(&path, Permissions::from_mode(0o700))
        .expect("make systemctl fixture executable");
    path
}

#[test]
fn validates_component_character_sets_and_random_id_formats() {
    for value in ["clash-verge", "org.example_app", "v2rayn.2"] {
        assert!(ScopeIdentity::validate_identifier(value, "test identifier").is_ok());
    }
    for value in ["", ".", "..", "bad/name", "bad name", "bad\\name", "注"] {
        assert!(ScopeIdentity::validate_identifier(value, "test identifier").is_err());
    }
    assert!(ScopeIdentity::validate_session_id("0123456789abcdef0123456789abcdef").is_ok());
    assert!(ScopeIdentity::validate_session_id("0123456789ABCDEF0123456789ABCDEF").is_err());
    let identity = identity();
    assert_eq!(
        identity
            .desktop_file_name()
            .strip_suffix(".desktop")
            .expect("desktop identity has a filename suffix")
            .len(),
        "managed-app-filechooser-clash-verge-app-".len() + 32
    );
    assert!(identity.unit_name().ends_with("-u0123456789abcdef.scope"));
    let generated_session =
        ScopeCoordinator::random_hex(16).expect("generate a random FileChooser session ID");
    let generated_nonce = ScopeCoordinator::random_hex(8).expect("generate a random scope nonce");
    assert!(ScopeIdentity::validate_session_id(&generated_session).is_ok());
    assert_eq!(generated_nonce.len(), 16);
    assert!(generated_nonce
        .bytes()
        .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)));
}

#[test]
fn enforces_desktop_and_systemd_name_length_limits() {
    let too_long = "a".repeat(220);
    assert!(ScopeIdentity::new(
        &too_long,
        "app",
        "0123456789abcdef0123456789abcdef",
        "0123456789abcdef",
    )
    .is_err());
    let name_boundary = ScopeIdentity::new(
        &"a".repeat(60),
        "app",
        "0123456789abcdef0123456789abcdef",
        "0123456789abcdef",
    )
    .expect("boundary identity has a valid systemd unit name");
    assert!(name_boundary
        .validate_name_max(name_boundary.desktop_file_name().len())
        .is_ok());
    assert!(name_boundary
        .validate_name_max(name_boundary.desktop_file_name().len() - 1)
        .is_err());
}

#[test]
fn inserts_the_session_option_before_the_launcher_separator() {
    let arguments = ScopeArguments::parse([
        "--manifest".into(),
        "/nix/store/plan.json".into(),
        "--systemd-run".into(),
        "/run/current-system/sw/bin/systemd-run".into(),
        "--systemctl".into(),
        "/run/current-system/sw/bin/systemctl".into(),
        "--launcher".into(),
        "/nix/store/runtime/bin/app-launcher".into(),
        "--".into(),
        "--manifest".into(),
        "/nix/store/plan.json".into(),
        "--bubblewrap".into(),
        "/nix/store/bwrap/bin/bwrap".into(),
        "--".into(),
        "argument with spaces".into(),
    ])
    .expect("parse scope command");
    let injected = arguments
        .launcher_arguments_with_session("0123456789abcdef0123456789abcdef")
        .expect("insert session ID");
    assert_eq!(injected[4], "--filechooser-session-id");
    assert_eq!(injected[5], "0123456789abcdef0123456789abcdef");
    assert_eq!(injected[6], "--");
    assert_eq!(injected[7], "argument with spaces");
    let systemd_arguments = ScopeCoordinator::systemd_run_argv(
        &identity(),
        Path::new("/nix/store/runtime/bin/app-launcher"),
        injected,
    );
    assert_eq!(systemd_arguments[0], "--user");
    assert_eq!(systemd_arguments[1], "--scope");
    assert_eq!(systemd_arguments[2], "--collect");
    assert!(systemd_arguments[3]
        .to_string_lossy()
        .starts_with("--unit=app-dotbase-"));
    assert_eq!(systemd_arguments[4], "--");
    assert_eq!(systemd_arguments[5], "/nix/store/runtime/bin/app-launcher");
    assert_eq!(
        systemd_arguments
            .last()
            .expect("application argv is present"),
        "argument with spaces"
    );
}

#[test]
fn launcher_manifest_must_match_scope_manifest_and_argv_keeps_arguments_separate() {
    let arguments = ScopeArguments::parse([
        "--manifest".into(),
        "/nix/store/plan.json".into(),
        "--systemd-run".into(),
        "/nix/store/systemd/bin/systemd-run".into(),
        "--systemctl".into(),
        "/nix/store/systemd/bin/systemctl".into(),
        "--launcher".into(),
        "/nix/store/runtime/bin/app-launcher".into(),
        "--".into(),
        "--manifest".into(),
        "/nix/store/plan.json".into(),
        "--".into(),
        "window title with spaces".into(),
    ])
    .expect("parse scope command");
    let injected = arguments
        .launcher_arguments_with_session("0123456789abcdef0123456789abcdef")
        .expect("inject session ID");
    assert_eq!(
        injected.last().expect("application argument exists"),
        "window title with spaces"
    );
    assert_eq!(injected[injected.len() - 2], "--");
    assert!(ScopeArguments::parse([
        "--manifest".into(),
        "/nix/store/other.json".into(),
        "--systemd-run".into(),
        "/systemd-run".into(),
        "--systemctl".into(),
        "/systemctl".into(),
        "--launcher".into(),
        "/app-launcher".into(),
        "--".into(),
        "--manifest".into(),
        "/nix/store/plan.json".into(),
        "--".into(),
    ])
    .is_err());
}

#[test]
fn desktop_publication_is_atomic_and_never_replaces_existing_targets() -> Result<()> {
    let temporary = TemporaryDirectory::new()?;
    let applications = applications(&temporary);
    let systemctl = systemctl_script(&temporary, "LoadState=loaded\nActiveState=inactive");
    let identity = identity();
    let desktop = DesktopIdentityFile::publish(
        &applications,
        &identity,
        Path::new("/nix/store/runtime/bin/app-launcher"),
        &systemctl,
    )?;
    let target = temporary
        .path()
        .join("applications")
        .join(identity.desktop_file_name());
    assert!(target.is_file());
    let contents = fs::read_to_string(&target)?;
    assert!(contents.contains(IDENTITY_MARKER));
    assert!(contents.contains(&format!("X-Dotbase-Unit={}", identity.unit_name())));
    assert_eq!(fs::metadata(&target)?.permissions().mode() & 0o777, 0o600);
    assert!(DesktopIdentityFile::publish(
        &applications,
        &identity,
        Path::new("/nix/store/runtime/bin/app-launcher"),
        &systemctl,
    )
    .is_err());
    let file_names = fs::read_dir(temporary.path().join("applications"))?
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name())
        .collect::<Vec<_>>();
    assert_eq!(file_names.len(), 1);
    assert_eq!(file_names[0], identity.desktop_file_name());
    drop(desktop);
    assert!(!target.exists());
    let leftovers = fs::read_dir(temporary.path().join("applications"))?
        .filter_map(|entry| entry.ok())
        .count();
    assert_eq!(leftovers, 0);
    Ok(())
}

#[test]
fn desktop_publication_rejects_symlink_targets_without_following_them() -> Result<()> {
    let temporary = TemporaryDirectory::new()?;
    let applications = applications(&temporary);
    let systemctl = systemctl_script(&temporary, "LoadState=loaded\nActiveState=inactive");
    let identity = identity();
    let target = temporary
        .path()
        .join("applications")
        .join(identity.desktop_file_name());
    let protected = temporary.path().join("protected-target");
    fs::write(&protected, "keep me")?;
    symlink(&protected, &target)?;

    assert!(DesktopIdentityFile::publish(
        &applications,
        &identity,
        Path::new("/nix/store/runtime/bin/app-launcher"),
        &systemctl,
    )
    .is_err());
    assert!(fs::symlink_metadata(&target)?.file_type().is_symlink());
    assert_eq!(fs::read_to_string(&protected)?, "keep me");
    let leftovers = fs::read_dir(temporary.path().join("applications"))?
        .filter_map(|entry| entry.ok())
        .count();
    assert_eq!(leftovers, 1);
    Ok(())
}

#[test]
fn cleanup_never_removes_a_replacement_file() -> Result<()> {
    let temporary = TemporaryDirectory::new()?;
    let applications = applications(&temporary);
    let systemctl = systemctl_script(&temporary, "LoadState=loaded\nActiveState=inactive");
    let identity = identity();
    let desktop = DesktopIdentityFile::publish(
        &applications,
        &identity,
        Path::new("/nix/store/runtime/bin/app-launcher"),
        &systemctl,
    )?;
    let target = temporary
        .path()
        .join("applications")
        .join(identity.desktop_file_name());
    fs::remove_file(&target)?;
    fs::write(&target, "replacement")?;
    drop(desktop);
    assert_eq!(fs::read_to_string(&target)?, "replacement");
    Ok(())
}

#[test]
fn scavenger_keeps_active_or_unqueryable_units_and_removes_inactive_identity_files() -> Result<()> {
    let temporary = TemporaryDirectory::new()?;
    let applications = applications(&temporary);
    let identity = identity();
    let active_systemctl = systemctl_script(&temporary, "LoadState=loaded\nActiveState=active");
    let active_file = DesktopIdentityFile::publish(
        &applications,
        &identity,
        Path::new("/nix/store/runtime/bin/app-launcher"),
        &active_systemctl,
    )?;
    let mut active_file = active_file;
    active_file.mark_scope_started();
    let active_path = temporary
        .path()
        .join("applications")
        .join(identity.desktop_file_name());
    drop(active_file);
    assert!(active_path.exists());
    let lock_probe = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&active_path)?;
    assert!(flock(&lock_probe, FlockOperation::NonBlockingLockExclusive).is_ok());
    drop(lock_probe);
    applications.scavenge(&active_systemctl)?;
    assert!(active_path.exists());

    let missing_systemctl = temporary.path().join("missing-systemctl");
    applications.scavenge(&missing_systemctl)?;
    assert!(active_path.exists());

    let inactive_systemctl =
        systemctl_script(&temporary, "LoadState=not-found\nActiveState=inactive");
    assert_eq!(
        DesktopIdentityFile::query_unit(&inactive_systemctl, identity.unit_name()),
        UnitState::Stopped
    );
    let contents = fs::read_to_string(&active_path)?;
    assert_eq!(
        ScopeIdentity::marked_unit(identity.desktop_file_name(), &contents),
        Some(identity.unit_name().to_owned())
    );
    applications.scavenge(&inactive_systemctl)?;
    assert!(!active_path.exists());
    Ok(())
}

#[test]
fn scavenger_requires_the_extension_marker_and_matching_unit_name() {
    let file_name =
        "managed-app-filechooser-clash-verge-app-0123456789abcdef0123456789abcdef.desktop";
    let unit = "app-dotbase-managed-app-filechooser-clash-verge-app-0123456789abcdef0123456789abcdef-u0123456789abcdef.scope";
    assert!(ScopeIdentity::stale_identity_file_name(file_name).is_some());
    assert_eq!(
        ScopeIdentity::marked_unit(
            file_name,
            &format!("{IDENTITY_MARKER}\nX-Dotbase-Unit={unit}\n"),
        ),
        Some(unit.to_owned())
    );
    assert!(ScopeIdentity::marked_unit(file_name, "Name=unmarked\n").is_none());
    assert!(ScopeIdentity::marked_unit(
        file_name,
        &format!("{IDENTITY_MARKER}\nX-Dotbase-Unit=app-wrong.scope\n")
    )
    .is_none());
}

#[test]
fn unit_status_queries_are_conservative() {
    let temporary = TemporaryDirectory::new().expect("create temporary directory");
    let active = systemctl_script(&temporary, "LoadState=loaded\nActiveState=active");
    let stopped = systemctl_script(&temporary, "LoadState=not-found\nActiveState=inactive");
    assert_eq!(
        DesktopIdentityFile::query_unit(&active, "app-test.scope"),
        UnitState::Active
    );
    assert_eq!(
        DesktopIdentityFile::query_unit(&stopped, "app-test.scope"),
        UnitState::Stopped
    );
    assert_eq!(
        DesktopIdentityFile::query_unit(&temporary.path().join("missing"), "app-test.scope"),
        UnitState::Unknown
    );
}
