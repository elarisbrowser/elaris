// SPDX-License-Identifier: GPL-3.0-only

use crate::engine::{Command, TabUpdate, Update, ViewCommand};
use elaris_ui::{Key, KeyEvent, Mods};

#[test]
fn fullscreen_reentry_keeps_page_keys() {
    for split in [false, true] {
        let (mut runtime, fake) = super::page_undo::window();
        runtime.poll = Some(crate::app::poll);
        let id = runtime.state.browser.active_tab().unwrap().id();
        if split {
            runtime.update(|state, tx| {
                let other = state.browser.open_tab("other.example").unwrap();
                state.browser.split = crate::browser::split::Split::of(&[other, id], 0.5);
                state.browser.activate_tab(id);
                tx.focus_when_shown(crate::ui::viewport::focus_key(&state.browser), false);
            });
        }
        runtime.frame(0.15);
        for full in [true, false, true, false] {
            let key = KeyEvent {
                key: Key::Text("f".into()),
                mods: Mods::default(),
            };
            runtime.key(key.clone());
            runtime.frame(0.016);
            let keys = fake
                .commands
                .try_iter()
                .filter_map(|command| match command {
                    Command::View(tab, ViewCommand::Key(key)) if tab == id => Some(key.pressed),
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert_eq!(keys, [true], "split={split} entering={full}");
            fake.updates
                .send(Update::Tab(id, TabUpdate::WebFullscreen(full)))
                .unwrap();
            if !split {
                runtime.frame(0.017);
            }
            runtime.set_full_screen(full);
            runtime.set_viewport(if full { (1920., 1080.) } else { (1280., 800.) }, 1.);
            runtime.frame(0.017);
            runtime.key_up(key);
            runtime.frame(0.017);
            let mut resizes = Vec::new();
            let mut releases = 0;
            for command in fake.commands.try_iter() {
                match command {
                    Command::View(tab, ViewCommand::Focus(false)) if tab == id => {
                        panic!("page lost focus")
                    }
                    Command::View(tab, ViewCommand::Key(event)) if tab == id && !event.pressed => {
                        releases += 1
                    }
                    Command::View(tab, ViewCommand::Resize { width, height, .. }) if tab == id => {
                        resizes.push((width, height))
                    }
                    _ => {}
                }
            }
            assert_eq!(releases, 1);
            if cfg!(target_os = "linux") {
                let expected = if full {
                    (1920, 1080)
                } else if split {
                    (503, 788)
                } else {
                    (1014, 788)
                };
                assert_eq!(resizes, [expected], "split={split} entering={full}");
            }
        }
    }
}

#[cfg(target_os = "linux")]
#[test]
fn window_blur_during_fullscreen_exit_releases_f_before_reentry() {
    let (mut runtime, fake) = super::page_undo::window();
    runtime.poll = Some(crate::app::poll);
    let id = runtime.state.browser.active_tab().unwrap().id();
    let key = KeyEvent {
        key: Key::Text("f".into()),
        mods: Mods::default(),
    };
    for full in [true, false, true] {
        runtime.key(key.clone());
        runtime.frame(0.017);
        fake.updates
            .send(Update::Tab(id, TabUpdate::WebFullscreen(full)))
            .unwrap();
        runtime.frame(0.017);
        if !full {
            for focused in [false, true] {
                runtime.window_focus(focused);
                runtime.update(|state, tx| crate::app::on_window_focus(state, focused, tx));
                runtime.frame(0.017);
            }
        }
        runtime.key_up(key.clone());
        runtime.frame(0.017);
        let keys = fake
            .commands
            .try_iter()
            .filter_map(|command| match command {
                Command::View(tab, ViewCommand::Key(key)) if tab == id => Some(key.pressed),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(keys, [true, false], "entering={full}");
    }
}

#[test]
fn fullscreen_resizes_even_when_the_compositor_keeps_the_window_size() {
    let (mut runtime, fake) = super::page_undo::window();
    runtime.poll = Some(crate::app::poll);
    let id = runtime.state.browser.active_tab().unwrap().id();
    runtime.frame(0.016);
    fake.updates
        .send(Update::Tab(id, TabUpdate::WebFullscreen(true)))
        .unwrap();
    runtime.frame(0.016);
    runtime.frame(0.1);
    assert!(fake.commands.try_iter().any(|command| matches!(
        command,
        Command::View(
            _,
            ViewCommand::Resize {
                width: 1280,
                height: 800,
                ..
            }
        )
    )));
}
