// SPDX-License-Identifier: GPL-3.0-only

//! Opt-in profile selection before any browser state or Ladybird helper is started.

use std::ffi::OsString;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io;
use std::path::Path;
use std::sync::OnceLock;

use elaris_core::paths::Paths;

static SELECTED: OnceLock<Profile> = OnceLock::new();

struct Profile {
    name: String,
    paths: Paths,
    // Held until process exit, including while macOS has no browser windows.
    _lock: File,
}

pub(crate) fn initialize() -> io::Result<()> {
    let Some(name) = parse(std::env::args_os().skip(1))? else {
        return Ok(());
    };
    if cfg!(all(target_os = "macos", feature = "sparkle-test-feed")) {
        return Err(io::Error::other(
            "--profile is unavailable in the Sparkle test fixture",
        ));
    }
    if std::env::var_os("ELARIS_LADYBIRD_PROFILE_DIR").is_some_and(|value| !value.is_empty()) {
        return Err(io::Error::other(
            "--profile cannot be combined with ELARIS_LADYBIRD_PROFILE_DIR",
        ));
    }
    let profile = Profile::open(&Paths::resolve()?, name)?;
    SELECTED
        .set(profile)
        .map_err(|_| io::Error::other("Profile already selected"))
}

#[cfg(not(test))]
pub(crate) fn paths() -> io::Result<Paths> {
    SELECTED
        .get()
        .map_or_else(Paths::resolve, |profile| Ok(profile.paths.clone()))
}

pub(crate) fn name() -> Option<&'static str> {
    SELECTED.get().map(|profile| profile.name.as_str())
}

fn parse(mut args: impl Iterator<Item = OsString>) -> io::Result<Option<String>> {
    let mut profile = None;
    while let Some(arg) = args.next() {
        if arg == "--" {
            break;
        }
        if arg == "--profile" {
            if profile.is_some() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Pass --profile only once",
                ));
            }
            let name = args.next().and_then(|value| value.into_string().ok());
            if let Some(name) = name.filter(|name| valid_name(name)) {
                profile = Some(name);
            } else {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "--profile needs a name of 1–32 lowercase letters, digits or hyphens (not default)",
                ));
            }
        } else if arg
            .to_str()
            .is_some_and(|arg| arg.starts_with("--profile="))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Use --profile NAME",
            ));
        }
    }
    Ok(profile)
}

fn valid_name(name: &str) -> bool {
    (1..=32).contains(&name.len())
        && name != "default"
        && name.as_bytes()[0].is_ascii_alphanumeric()
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

impl Profile {
    fn open(default: &Paths, name: String) -> io::Result<Self> {
        if !valid_name(&name) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Invalid profile name",
            ));
        }
        let parent = default.application_dir.join("profiles");
        let root = parent.join(&name);
        // Reject aliases at each managed directory before the storage layer opens any files.
        // The existing application directory may legitimately be symlinked by its owner.
        fs::create_dir_all(&default.application_dir)?;
        create_profile_dir(&parent)?;
        create_profile_dir(&root)?;
        let paths = Paths::isolated(root.clone());
        create_profile_dir(&paths.profile_dir)?;
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(root.join("instance.lock"))?;
        lock.try_lock().map_err(|error| match error {
            TryLockError::WouldBlock => io::Error::new(
                io::ErrorKind::WouldBlock,
                format!("Profile \"{name}\" is already open"),
            ),
            TryLockError::Error(error) => error,
        })?;
        Ok(Self {
            name,
            paths,
            _lock: lock,
        })
    }
}

fn create_profile_dir(path: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    match builder.create(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            if fs::symlink_metadata(path)?.is_dir() {
                Ok(())
            } else {
                Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Profile directory is not a real directory",
                ))
            }
        }
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_args(args: &[&str]) -> io::Result<Option<String>> {
        parse(args.iter().map(OsString::from))
    }

    #[test]
    fn selection_does_not_fall_back_on_invalid_input() {
        assert_eq!(parse_args(&["https://example.com"]).unwrap(), None);
        assert_eq!(
            parse_args(&["--profile", "work-2"]).unwrap().as_deref(),
            Some("work-2")
        );
        for args in [
            &["--profile"][..],
            &["--profile", "default"],
            &["--profile", "../default"],
            &["--profile", "Work"],
            &["--profile", "--private"],
            &["--profile=work"],
            &["--profile", "work", "--profile", "personal"],
        ] {
            assert!(parse_args(args).is_err(), "{args:?}");
        }
    }

    fn default_paths(root: &Path) -> Paths {
        Paths::resolve_with(
            elaris_core::paths::Platform::Linux,
            None,
            Some(root),
            None,
            None,
            None,
            false,
        )
        .unwrap()
    }

    #[test]
    fn named_profiles_do_not_touch_default_and_can_open_side_by_side() {
        let home = tempfile::tempdir().unwrap();
        let default = default_paths(home.path());
        default.create_directories().unwrap();
        fs::write(&default.session_file, "existing session").unwrap();
        fs::write(&default.config_file, "existing config").unwrap();
        let work = Profile::open(&default, "work".into()).unwrap();
        let personal = Profile::open(&default, "personal".into()).unwrap();
        for path in [&work.paths, &personal.paths] {
            assert_ne!(path.profile_dir, default.profile_dir);
            assert!(path.config_file.starts_with(&path.application_dir));
            assert!(path.bookmarks_file.starts_with(&path.application_dir));
            assert!(!path.config_file.exists());
            assert!(!path.session_file.exists());
        }
        assert_ne!(work.paths, personal.paths);
        fs::write(&work.paths.session_file, "work session").unwrap();
        assert!(!personal.paths.session_file.exists());
        assert_eq!(
            fs::read_to_string(&default.session_file).unwrap(),
            "existing session"
        );
        assert_eq!(
            fs::read_to_string(&default.config_file).unwrap(),
            "existing config"
        );
        assert_eq!(
            Profile::open(&default, "work".into()).err().unwrap().kind(),
            io::ErrorKind::WouldBlock
        );
        drop(work);
        let reopened = Profile::open(&default, "work".into()).unwrap();
        assert_eq!(
            fs::read_to_string(reopened.paths.session_file).unwrap(),
            "work session"
        );
    }

    #[test]
    fn real_session_store_reopens_each_profiles_own_tabs() {
        use crate::storage::{Session, SessionTab, Storage};

        let home = tempfile::tempdir().unwrap();
        let default = default_paths(home.path());
        let save = |paths: &Paths, name: &str| {
            let storage = Storage::open(paths.clone()).unwrap();
            let session = Session::new(
                vec![SessionTab {
                    url: format!("https://example.com/{name}"),
                    title: name.to_owned(),
                    favicon: None,
                    pinned_page: None,
                }],
                0,
            );
            storage
                .commit_merged_session(vec![session.clone()])
                .unwrap();
            session
        };
        let default_session = save(&default, "default");
        let work = Profile::open(&default, "work".into()).unwrap();
        let personal = Profile::open(&default, "personal".into()).unwrap();
        let work_session = save(&work.paths, "work");
        let personal_session = save(&personal.paths, "personal");
        drop(work);
        drop(personal);
        let work = Profile::open(&default, "work".into()).unwrap();
        let personal = Profile::open(&default, "personal".into()).unwrap();
        for (paths, expected) in [
            (default, default_session),
            (work.paths.clone(), work_session),
            (personal.paths.clone(), personal_session),
        ] {
            assert_eq!(
                Storage::open(paths).unwrap().take_sessions(),
                Some(vec![expected])
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_profile_directory_cannot_alias_default() {
        let home = tempfile::tempdir().unwrap();
        let default = default_paths(home.path());
        default.create_directories().unwrap();
        let parent = default.application_dir.join("profiles");
        fs::create_dir(&parent).unwrap();
        std::os::unix::fs::symlink(&default.application_dir, parent.join("work")).unwrap();
        assert!(Profile::open(&default, "work".into()).is_err());
    }
}
