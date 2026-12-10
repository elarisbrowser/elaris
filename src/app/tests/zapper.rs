// SPDX-License-Identifier: GPL-3.0-only

use super::*;
use crate::app::content_blocking::Dialog;
use crate::engine::{
    Command, Engine, FakeEngine, TabUpdate, Update, ViewCommand, ZapperCommand, ZapperUpdate,
};
use crate::tab::TabId;
use elaris_core::settings::MAX_CUSTOM_CONTENT_BLOCKER_FILTERS_BYTES;
use elaris_core::zapper::ElementTree;
use elaris_ui::{Env, Key, KeyEvent, Mods, Runtime, TextEdit};

const PAGE: [f32; 2] = [700.0, 400.0];
const RULE: &str = "example.com###ad";
const ELEMENTS: &str = r#"{"target":3,"elements":[[1,-1,"html",{}],[2,0,"body",{}],
    [3,1,"div",{"id":"wrap"}],[4,2,"div",{"id":"ad"}]]}"#;

struct Window {
    runtime: Runtime<AppState>,
    fake: FakeEngine,
    tab: TabId,
    clock: f64,
}

impl Window {
    fn new(private: bool) -> Self {
        let mut state = AppState::new(None);
        if private {
            state.make_private();
        }
        let tab = state.browser.open_tab("https://example.com/").unwrap();
        state.browser.activate_tab(tab);
        let (engine, fake) = Engine::fake();
        state.browser.connect(engine);
        let mut window = Self {
            runtime: Runtime::new(
                state,
                crate::ui::view,
                (1080.0, 720.0),
                Env::new(false, 1.0),
            ),
            fake,
            tab,
            clock: 0.0,
        };
        window.runtime.on_key = Some(crate::shortcuts::on_key);
        window.settle();
        window.tell(Update::Tab(
            tab,
            TabUpdate::NavigationCommitted("https://example.com/".into()),
        ));
        window
    }

    fn settle(&mut self) {
        for _ in 0..30 {
            self.clock += 0.016;
            self.runtime.frame(self.clock);
        }
    }

    fn tell(&mut self, update: Update) {
        self.fake.updates.send(update).unwrap();
        self.poll();
    }

    fn poll(&mut self) {
        let clock = self.clock;
        self.runtime
            .update_if(|state, tx| crate::app::poll(state, clock, tx));
        self.settle();
    }

    fn key(&mut self, key: Key, mods: Mods) {
        self.runtime.key(KeyEvent { key, mods });
        self.settle();
    }

    fn hold(&mut self, key: Key) {
        let mods = Mods::default();
        self.runtime.repeat_key(KeyEvent { key, mods });
        self.settle();
    }

    fn shortcut(&mut self) {
        self.key(
            Key::Command('x'),
            Mods {
                cmd: true,
                shift: true,
                ..Mods::default()
            },
        );
    }

    fn click(&mut self, [x, y]: [f32; 2]) {
        self.runtime.pointer_move(x, y);
        self.runtime.pointer_down(x, y);
        self.runtime.pointer_up(x, y);
        self.settle();
    }

    fn rect(&self, key: &str) -> Option<[f32; 4]> {
        self.runtime
            .elements()
            .into_iter()
            .find(|element| element.key.as_deref() == Some(key) && !element.exiting)
            .map(|element| element.rect)
    }

    fn press(&mut self, key: &str) {
        let [x, y, w, h] = self.rect(key).unwrap_or_else(|| panic!("no {key}"));
        self.click([x + w / 2.0, y + h / 2.0]);
    }

    fn awaited(&self) -> u64 {
        let request = self.runtime.state.browser.zapper_awaits();
        request.expect("a question to the page")
    }

    fn elements(&mut self) {
        let request = self.awaited();
        let tree = ElementTree::parse(ELEMENTS).map(Box::new);
        self.tell(Update::Zapper(
            self.tab,
            ZapperUpdate::Elements(request, tree),
        ));
    }

    fn choose(&mut self) {
        self.shortcut();
        self.click(PAGE);
        let picked = ZapperUpdate::Picked(self.awaited(), 4);
        self.tell(Update::Zapper(self.tab, picked));
        self.elements();
    }

    fn undo_key(&mut self) {
        let mods = Mods {
            cmd: true,
            ..Mods::default()
        };
        self.key(Key::Command('z'), mods);
    }

    fn filters(&self) -> &str {
        &self.runtime.state.settings.content_blocking.custom_filters
    }

    fn sent(&self) -> Vec<Command> {
        self.fake.commands.try_iter().collect()
    }

    fn toast(&self) -> Option<&str> {
        let toast = self.runtime.state.toasts.shown.last()?;
        Some(toast.toast.message.as_ref())
    }
}

#[test]
fn hiding_an_element_saves_its_rule_and_undo_removes_only_that() {
    let mut window = Window::new(false);
    window
        .runtime
        .state
        .settings
        .content_blocking
        .custom_filters = "||mine.example^".into();
    window.choose();
    let [x, y, w, h] = window.rect("zapper-bar").unwrap();
    assert!(x >= 0.0 && y >= 0.0 && x + w <= 1080.0 && y + h <= 720.0);
    window.sent();

    window.press("zapper-hide");
    assert_eq!(window.filters(), "||mine.example^", "not checked again yet");
    window.elements();
    let saved = window.filters().to_owned();
    assert_eq!(saved.lines().collect::<Vec<_>>(), ["||mine.example^", RULE]);
    assert!(
        window
            .sent()
            .contains(&Command::SetCustomContentBlockerFilters(saved))
    );

    window.press("zapper-undo");
    assert_eq!(window.filters().trim_end(), "||mine.example^");
    let restored = window.filters().to_owned();
    assert!(
        window
            .sent()
            .contains(&Command::SetCustomContentBlockerFilters(restored))
    );
    assert!(window.rect("zapper-bar").is_none());
}

#[test]
fn hiding_and_undoing_keep_filters_written_in_the_file_by_hand() {
    let data = tempfile::tempdir().unwrap();
    let paths = crate::storage::Paths::resolve_with(
        elaris_core::paths::Platform::MacOs,
        Some(data.path()),
        None,
        None,
        None,
        None,
        false,
    )
    .unwrap();
    let storage = std::sync::Arc::new(crate::storage::Storage::open(paths.clone()).unwrap());
    let by_hand = "# note\n[content_blocking]\ncustom_filters = \"||hand.example^\" # mine\n\n[elaris_schema]\nconfig_version = 1\n";
    std::fs::write(&paths.config_file, by_hand).unwrap();
    let file = || {
        storage.flush_on_close().unwrap();
        std::fs::read_to_string(&paths.config_file).unwrap()
    };

    let mut window = Window::new(false);
    window.runtime.state.storage = Some(storage.clone());
    window.choose();
    window.press("zapper-hide");
    window.elements();
    let hidden = file();
    assert!(hidden.contains("||hand.example^") && hidden.contains(RULE));

    window.undo_key();
    assert_eq!(file(), by_hand);

    // Saved in order when nothing waits in between.
    window.choose();
    window.press("zapper-hide");
    window.elements();
    window.undo_key();
    assert_eq!(file(), by_hand);
}

#[test]
fn the_keyboard_steers_confirms_and_cancels() {
    let mut window = Window::new(false);
    window.choose();
    window.sent();
    window.key(Key::Up, Mods::default());
    window.key(Key::Down, Mods::default());
    let highlight = |node| {
        Command::View(
            window.tab,
            ViewCommand::Zapper(ZapperCommand::Highlight(node)),
        )
    };
    assert_eq!(window.sent(), [highlight(3), highlight(4)]);
    window.key(Key::Enter, Mods::default());
    let late = window.awaited();
    window.key(Key::Escape, Mods::default());
    let tree = ElementTree::parse(ELEMENTS).map(Box::new);
    let update = ZapperUpdate::Elements(late, tree);
    window.tell(Update::Zapper(window.tab, update));
    assert_eq!(window.filters(), "", "Escape wins over a pending confirm");
    assert!(window.rect("zapper-bar").is_none());

    window.shortcut();
    assert!(window.rect("zapper-bar").is_some());
    window.shortcut();
    assert!(window.rect("zapper-bar").is_none());
}

#[test]
fn private_windows_never_touch_the_saved_filters() {
    let mut window = Window::new(true);
    let before = window.runtime.state.settings.clone();
    window.choose();
    window.press("zapper-hide");
    window.elements();
    window.tell(Update::Zapper(
        window.tab,
        ZapperUpdate::PrivateRule(RULE.into(), Ok(())),
    ));
    window.press("zapper-undo");
    assert!(window.runtime.state.settings == before);
    let sent = window.sent();
    for add in [true, false] {
        assert!(sent.contains(&Command::PrivateHideRule(window.tab, RULE.into(), add)));
    }
    assert!(
        !sent
            .iter()
            .any(|command| matches!(command, Command::SetCustomContentBlockerFilters(_)))
    );
}

#[test]
fn it_explains_why_it_cannot_start_or_save() {
    let mut window = Window::new(false);
    window.runtime.state.settings.content_blocking.enabled = false;
    window.shortcut();
    assert!(window.rect("zapper-bar").is_none());
    assert_eq!(
        window.toast(),
        Some("Turn on content blocking to hide elements")
    );

    let mut window = Window::new(false);
    window
        .runtime
        .state
        .settings
        .content_blocking
        .custom_filters = RULE.into();
    window.choose();
    window.press("zapper-hide");
    window.elements();
    assert_eq!(window.filters(), RULE);
    assert_eq!(
        window.toast(),
        Some("This element is already in your custom filters")
    );
}

#[test]
fn opening_find_stops_the_choice() {
    let mut window = Window::new(false);
    window.shortcut();
    assert!(window.runtime.state.browser.zapper_picking());
    window.runtime.state.find_open = true;
    window.poll();
    assert!(!window.runtime.state.browser.zapper_picking());
}

#[test]
fn the_keyboard_undoes_a_hide_or_closes_its_bar() {
    let mut window = Window::new(false);
    for undo in [true, false] {
        window.choose();
        window.hold(Key::Enter);
        assert_eq!(window.runtime.state.browser.zapper_awaits(), None);
        window.key(Key::Enter, Mods::default());
        window.hold(Key::Enter);
        window.elements();
        // Still held, and pressed again.
        window.hold(Key::Enter);
        window.key(Key::Enter, Mods::default());
        assert_eq!(window.filters().trim_end(), RULE);
        assert!(window.rect("zapper-undo").is_some());

        window.sent();
        window.key(Key::Text("a".into()), Mods::default());
        assert!(window.sent().iter().any(
            |command| matches!(command, Command::View(_, ViewCommand::Key(event)) if event.pressed)
        ));

        if undo {
            window.undo_key();
            assert_eq!(window.filters(), "");
        } else {
            window.key(Key::Escape, Mods::default());
            assert_eq!(window.filters().trim_end(), RULE);
        }
        assert!(window.rect("zapper-bar").is_none());
    }
}

#[test]
fn turning_content_blocking_off_ends_the_choice() {
    for private in [false, true] {
        for confirmed in [false, true] {
            let mut window = Window::new(private);
            window.choose();
            if confirmed {
                window.press("zapper-hide");
            }
            let request = window.runtime.state.browser.zapper_awaits().unwrap_or(0);
            window.sent();
            // As another window does. The answer to the confirm is in by the next poll.
            window.runtime.state.settings.content_blocking.enabled = false;
            let tree = ElementTree::parse(ELEMENTS).map(Box::new);
            let update = ZapperUpdate::Elements(request, tree);
            window.tell(Update::Zapper(window.tab, update));
            assert!(window.rect("zapper-bar").is_none());
            assert_eq!(
                window.toast(),
                Some("Turn on content blocking to hide elements")
            );
            assert_eq!(window.filters(), "");
            let sent = window.sent();
            let stop = ViewCommand::Zapper(ZapperCommand::Stop);
            assert!(sent.contains(&Command::View(window.tab, stop)));
            assert!(!sent.iter().any(|command| matches!(
                command,
                Command::PrivateHideRule(..) | Command::SetCustomContentBlockerFilters(_)
            )));
        }
    }
}

/// Opens the Custom filters editor and types `draft`.
fn edit_filters(state: &mut AppState, draft: &str) {
    state.open_custom_content_blocker_rules();
    state.custom_content_blocker_filters = TextEdit::new(draft.to_owned());
}

fn wait_for_filter_check(state: &AppState) {
    let start = std::time::Instant::now();
    while state.custom_filter_validation.is_pending() {
        assert!(
            start.elapsed().as_secs() < 10,
            "the filters were not checked"
        );
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

/// Polls until the save is through or refused.
fn finish_filter_save(window: &mut Window) {
    for _ in 0..3 {
        wait_for_filter_check(&window.runtime.state);
        window.poll();
    }
}

#[test]
fn saving_the_filter_editor_keeps_rules_added_by_other_windows() {
    let added = format!("{RULE}\nexample.com###other\n");
    // Before the save, during its check, and after it.
    for step in 0..3 {
        let mut window = Window::new(false);
        let state = &mut window.runtime.state;
        edit_filters(state, "||draft.example^");
        // What bringing in the other windows' settings does.
        let add = |state: &mut AppState, now| {
            if step == now {
                state.settings.content_blocking.custom_filters = added.clone();
            }
        };
        add(state, 0);
        state.save_custom_content_blocker_rules();
        add(state, 1);
        wait_for_filter_check(state);
        add(state, 2);
        finish_filter_save(&mut window);
        assert_eq!(
            window.filters().lines().collect::<Vec<_>>(),
            ["||draft.example^", RULE, "example.com###other"]
        );
        assert_eq!(window.runtime.state.content_blocking_dialog, None);
    }
}

#[test]
fn an_invalid_filter_is_reported_only_while_it_is_still_there() {
    for fixed in [true, false] {
        let mut window = Window::new(false);
        let state = &mut window.runtime.state;
        edit_filters(state, "||draft.example^");
        let invalid = "||broken.example^$unknownoption";
        state.settings.content_blocking.custom_filters = invalid.to_owned();
        state.save_custom_content_blocker_rules();
        wait_for_filter_check(state);
        if fixed {
            state.settings.content_blocking.custom_filters.clear();
        }
        window.poll();
        let state = &window.runtime.state;
        assert_eq!(state.content_blocking_error.is_some(), !fixed);
        if !fixed {
            assert!(!state.custom_filter_validation.is_pending());
            assert_eq!(state.content_blocking_dialog, Some(Dialog::CustomRules));
        }
        finish_filter_save(&mut window);
        let saved = if fixed { "||draft.example^" } else { invalid };
        assert_eq!(window.filters(), saved);
    }
}

#[test]
fn a_rule_typed_in_the_filter_editor_survives_hiding_and_undoing_it() {
    let mut window = Window::new(false);
    window.choose();
    window.runtime.state.browser.zap();
    edit_filters(&mut window.runtime.state, RULE);
    window.elements();
    assert!(window.filters().contains(RULE));
    window.undo_key();
    assert_eq!(window.filters(), "");
    window.runtime.state.save_custom_content_blocker_rules();
    finish_filter_save(&mut window);
    assert_eq!(window.filters(), RULE);
}

#[test]
fn filters_that_get_too_large_with_another_windows_rule_are_not_saved() {
    let mut window = Window::new(false);
    let state = &mut window.runtime.state;
    let draft = format!(
        "!{}",
        "x".repeat(MAX_CUSTOM_CONTENT_BLOCKER_FILTERS_BYTES - 1)
    );
    edit_filters(state, &draft);
    state.settings.content_blocking.custom_filters = RULE.to_owned();
    state.save_custom_content_blocker_rules();
    finish_filter_save(&mut window);
    assert_eq!(window.filters(), RULE);
    let state = &window.runtime.state;
    assert_eq!(state.content_blocking_dialog, Some(Dialog::CustomRules));
    assert_eq!(state.custom_content_blocker_filters.text, draft);
    assert_eq!(
        state.content_blocking_error.as_deref(),
        Some("Custom filters must not exceed 4 MiB.")
    );
}
