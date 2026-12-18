// SPDX-License-Identifier: GPL-3.0-only

use elaris_core::paths::Paths;
use elaris_ui::Tx;
use std::{fs, path::PathBuf};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Step {
    Welcome,
    Preferences,
    Bookmarks,
}

pub(crate) struct Setup {
    #[cfg(target_os = "macos")]
    pub audio: crate::platform::macos::haptics::SetupAudio,
    pending: Option<PathBuf>,
    pub step: Step,
    pub progress: f32,
    started: Option<f64>,
    intro: bool,
}

impl Setup {
    // Check before storage creates the history database. A pending file keeps
    // interrupted launches eligible even after the first preference is saved.
    pub fn detect(paths: &Paths, replay: bool) -> Option<Self> {
        let pending = Self::pending_file(paths);
        if pending.is_none() && !replay {
            return None;
        }
        Some(Self {
            #[cfg(target_os = "macos")]
            audio: crate::platform::macos::haptics::SetupAudio::prepare(),
            pending,
            step: Step::Welcome,
            progress: 0.,
            started: None,
            intro: true,
        })
    }

    // A replay on an existing profile must not schedule another first run.
    fn pending_file(paths: &Paths) -> Option<PathBuf> {
        let pending = paths.application_dir.join("setup.pending");
        if !pending.exists() {
            if [
                &paths.history_file,
                &paths.session_file,
                &paths.config_file,
                &paths.bookmarks_file,
                &paths.passport_file,
            ]
            .iter()
            .any(|p| p.exists())
            {
                return None;
            }
            fs::create_dir_all(&paths.application_dir).ok()?;
            fs::File::create_new(&pending).ok()?;
        }
        Some(pending)
    }

    pub fn animate(&mut self, clock: f64, reduced: bool, tx: &mut Tx) -> bool {
        if self.progress >= 1. {
            return false;
        }
        if self.intro && self.started.is_none() {
            tx.add_font(include_bytes!("../../assets/fonts/allo/AlloVariable.ttf").as_slice());
        }
        let duration = if self.intro { 1.55 } else { 0.24 };
        self.progress = if reduced {
            1.
        } else {
            ((clock - *self.started.get_or_insert(clock)) as f32 / duration).clamp(0., 1.)
        };
        if self.progress < 1. {
            tx.wake_after(std::time::Duration::ZERO);
        }
        true
    }

    pub fn intro(&self) -> bool {
        self.intro && self.progress < 1.
    }
}

impl super::AppState {
    pub(crate) fn setup_step(&mut self, next: Option<Step>, tx: &mut Tx) {
        let Some(setup) = self.setup.as_mut() else {
            return;
        };
        if let Some(step) = next {
            // The setup clock drives the entrance. Rune’s default crossfade would
            // superimpose the previous page on the new controls.
            tx.instant();
            setup.step = step;
            setup.intro = false;
            setup.started = None;
            setup.progress = 0.;
            tx.wake_after(std::time::Duration::ZERO);
        } else {
            if let Some(path) = &setup.pending
                && let Err(error) = fs::remove_file(path)
            {
                elaris_core::log::error!("setup", "Cannot finish setup: {error}");
            }
            if !self.reduced_motion() {
                tx.animated();
            }
            self.setup = None;
            tx.set_window_size_limits(Some(crate::ui::WINDOW_MIN_SIZE), None);
            tx.set_resize_anchor(elaris_ui::ResizeAnchor::Center);
            tx.resize_window(crate::ui::theme::WINDOW_SIZE);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn setup_resumes_until_completed_and_skips_existing_installations() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::resolve_with(
            elaris_core::paths::Platform::Linux,
            Some(dir.path()),
            None,
            None,
            None,
            None,
            false,
        )
        .unwrap();
        let setup = Setup::detect(&paths, false).unwrap();
        fs::write(&paths.history_file, []).unwrap();
        assert!(Setup::detect(&paths, false).is_some());
        fs::remove_file(setup.pending.unwrap()).unwrap();
        assert!(Setup::detect(&paths, false).is_none());
        let replay = Setup::detect(&paths, true).unwrap();
        assert!(replay.pending.is_none());
        assert!(Setup::detect(&paths, false).is_none());
    }
}
