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
    pub finishing: bool,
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
            finishing: false,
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
        let duration = if self.finishing {
            crate::ui::theme::SETUP_EXIT_SECONDS
        } else if self.intro {
            1.55
        } else {
            0.24
        };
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

    /// How far the browser has assembled behind the closing setup, or `None` outside the exit.
    pub fn entrance(&self) -> Option<f32> {
        self.finishing.then_some(self.progress)
    }

    pub fn intro(&self) -> bool {
        self.intro && self.progress < 1.
    }
}

impl super::AppState {
    pub(crate) fn poll_setup(&mut self, clock: f64, tx: &mut Tx) -> bool {
        let reduced = self.reduced_motion();
        let Some(setup) = self.setup.as_mut() else {
            return false;
        };
        let changed = setup.animate(clock, reduced, tx);
        if setup.finishing && setup.progress >= 1. {
            self.setup = None;
        }
        changed
    }

    pub(crate) fn setup_step(&mut self, next: Option<Step>, tx: &mut Tx) {
        let reduced = self.reduced_motion();
        let Some(setup) = self.setup.as_mut() else {
            return;
        };
        if setup.finishing {
            return;
        }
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
            if reduced {
                self.setup = None;
                tx.instant();
            } else {
                setup.intro = false;
                setup.finishing = true;
                setup.started = None;
                setup.progress = 0.;
                tx.animated();
                tx.motion(crate::ui::theme::SIDEBAR_TOGGLE);
                tx.wake_after(std::time::Duration::ZERO);
            }
            tx.set_window_size_limits(Some(crate::ui::WINDOW_MIN_SIZE), None);
            #[cfg(elaris_ui = "macos")]
            if let Some(window) = super::native_window(self.window_id) {
                crate::platform::macos::window::finish_setup(&window);
            }
            tx.set_resize_anchor(elaris_ui::ResizeAnchor::Center);
            tx.resize_window(crate::ui::theme::AFTER_SETUP_SIZE);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exit_keeps_setup_mounted_during_expansion_unless_motion_is_reduced() {
        for reduced in [false, true] {
            let mut state = crate::app::AppState::new(None);
            state.settings.reduce_motion = reduced;
            state.setup = Some(Setup {
                #[cfg(target_os = "macos")]
                audio: crate::platform::macos::haptics::SetupAudio::prepare(),
                pending: None,
                step: Step::Bookmarks,
                progress: 1.,
                started: None,
                intro: false,
                finishing: false,
            });
            let mut tx = Tx::default();
            state.setup_step(None, &mut tx);
            assert_eq!(state.setup.is_none(), reduced);
            state.poll_setup(0., &mut tx);
            state.poll_setup(0.3, &mut tx);
            assert_eq!(state.setup.is_some(), !reduced);
            state.poll_setup(1.8, &mut tx);
            assert!(state.setup.is_none());
        }
    }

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
