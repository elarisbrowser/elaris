// SPDX-License-Identifier: GPL-3.0-only

use crate::app::{
    AppState,
    onboarding::{Setup, Step},
};
use crate::platform::haptics::{self, Haptic};
use elaris_bookmark_import::Source;
use elaris_core::{address::SearchEngine, settings::SidebarSide};
use elaris_ui::{
    Color, El, Tx, col, el, row, text,
    tok::{TextStyle, space, type_},
};

const WHITE: Color = Color::WHITE;

fn button(label: &str, primary: bool, action: impl Fn(&mut AppState, &mut Tx) + 'static) -> El {
    row()
        .key(format!("setup-{label}"))
        .role("button")
        .label(label)
        .focusable(true)
        .focus_ring(2., 3., WHITE)
        .cursor(elaris_ui::Cursor::Pointer)
        .center()
        .h(36.)
        .px(space::S3)
        .radius(10.)
        .fill(if primary { WHITE } else { WHITE.alpha(0.13) })
        .hover_fill(if primary {
            WHITE.alpha(0.88)
        } else {
            WHITE.alpha(0.23)
        })
        .press_brightness(0.85)
        .child(text(label.to_owned()).font(type_::TITLE).color(if primary {
            Color::BLACK
        } else {
            WHITE
        }))
        .on_press_tx(move |s: &mut AppState, tx| {
            haptics::play(Haptic::Tick);
            #[cfg(target_os = "macos")]
            if let Some(setup) = &s.setup {
                setup.audio.play();
            }
            action(s, tx)
        })
}

fn heading(title: &str, size: f32) -> El {
    text(title.to_owned())
        .font(TextStyle {
            tracking: -size * 0.045,
            ..TextStyle::new(size, 780.)
        })
        .color(WHITE)
}

fn line(label: &str) -> El {
    row()
        .role("radiogroup")
        .label(label)
        .w(508.)
        .items_center()
        .justify_between()
        .child(text(label.to_owned()).font(type_::TITLE).color(WHITE))
}

fn choice(label: &str, selected: bool, action: impl Fn(&mut AppState, &mut Tx) + 'static) -> El {
    button(label, selected, action)
        .role("radio")
        .checked(selected)
}

fn preferences(state: &AppState) -> El {
    use SearchEngine::*;
    let settings = &state.settings;
    let mut engines = row().gap(space::S1);
    for engine in [Google, DuckDuckGo, Brave, Bing] {
        engines = engines.child(choice(
            engine.label(&[]),
            settings.search_engine == engine,
            move |s, _| s.set_search_engine(engine),
        ));
    }
    let mut sides = row().gap(space::S1);
    for (side, name) in [(SidebarSide::Left, "Left"), (SidebarSide::Right, "Right")] {
        sides = sides.child(choice(name, settings.sidebar_side == side, move |s, _| {
            s.set_sidebar_side(side)
        }));
    }
    let blocking = settings.content_blocking.enabled;
    col()
        .items_center()
        .gap(space::S3)
        .child(heading("Make Elaris yours", 34.))
        .child(preview(settings.sidebar_side))
        .child(line("Search engine").child(engines))
        .child(line("Sidebar").child(sides))
        .child(
            line("Content blocking").child(
                row()
                    .gap(space::S1)
                    .child(choice("On", blocking, |s, _| s.set_content_blocking(true)))
                    .child(choice("Off", !blocking, |s, _| {
                        s.set_content_blocking(false)
                    })),
            ),
        )
        .child(
            row()
                .gap(space::S2)
                .child(button("Back", false, |s, t| {
                    s.setup_step(Some(Step::Welcome), t)
                }))
                .child(button("Continue  →", true, |s, t| {
                    s.setup_step(Some(Step::Bookmarks), t)
                })),
        )
}

fn preview(side: SidebarSide) -> El {
    let bar = col()
        .gap(5.)
        .w(48.)
        .child(
            row()
                .gap(3.)
                .children((0..3).map(|_| el().size(4., 4.).radius(2.).fill(WHITE.alpha(0.68)))),
        )
        .children([0.32, 0.15, 0.15].map(|a| el().size(46., 10.).radius(3.).fill(WHITE.alpha(a))));
    let page = col()
        .size(130., 94.)
        .radius(6.)
        .fill(WHITE.alpha(0.93))
        .center()
        .gap(6.)
        .child(
            el().size(20., 20.)
                .radius(10.)
                .gradient(brand()[0], brand()[2]),
        )
        .child(el().size(76., 6.).radius(3.).fill(Color::BLACK.alpha(0.09)));
    row()
        .padding(6.)
        .radius(11.)
        .gap(5.)
        .fill(WHITE.alpha(0.19))
        .border(1., WHITE.alpha(0.38))
        .children(if side == SidebarSide::Left {
            [bar, page]
        } else {
            [page, bar]
        })
}

fn bookmarks(state: &AppState) -> El {
    let import = &state.bookmark_import;
    let mut body = col()
        .items_center()
        .gap(space::S3)
        .child(heading("Bring your bookmarks", 34.))
        .child(
            text("Choose a browser or an exported HTML, JSON or Safari plist file.")
                .font(type_::BODY)
                .color(WHITE),
        );
    if let Some(source) = &import.running {
        body = body.child(text(format!("Importing {source}…")).color(WHITE));
    } else {
        let sources: Vec<_> = Source::ALL
            .into_iter()
            .filter(|s| import.is_available(*s))
            .collect();
        for group in sources.chunks(4) {
            body = body.child(
                row()
                    .gap(space::S2)
                    .children(group.iter().copied().map(|source| {
                        button(source.label(), false, move |s, _| {
                            s.import_bookmarks_from(source)
                        })
                    })),
            );
        }
        body = body.child(button(
            "Choose file…",
            false,
            AppState::import_bookmarks_from_file,
        ));
        if let Some(status) = &import.status {
            body = body.child(
                text(status.message.clone())
                    .align(elaris_ui::Align::Center)
                    .w(460.)
                    .wrap()
                    .font(type_::BODY)
                    .color(WHITE),
            );
            if status.needs_disk_access {
                body = body.child(button("Open Full Disk Access", false, |s, _| {
                    s.open_disk_access_settings()
                }));
            }
        } else {
            body = body.child(
                text("You can also import later in Settings.")
                    .font(type_::BODY)
                    .color(WHITE.alpha(0.8)),
            );
        }
    }
    body.child(
        row()
            .gap(space::S2)
            .child(button("Back", false, |s, t| {
                s.setup_step(Some(Step::Preferences), t)
            }))
            .child(button("Start browsing  →", true, |s, t| {
                s.setup_step(None, t)
            })),
    )
}

// assets/brand-kit/source.json
fn brand() -> [Color; 3] {
    ["#76b4fb", "#bbd9fc", "#5e5dfb"].map(|hex| elaris_ui::color::hex(hex).unwrap_or(WHITE))
}
fn layer() -> El {
    el().pin(Some(0.), Some(0.), Some(0.), Some(0.))
}

pub(super) fn view(state: &AppState, setup: &Setup) -> El {
    let [blue, ice, violet] = brand();
    let mut root = col()
        .w_full()
        .h_full()
        .center()
        .gradient(violet, blue)
        .child(layer().radial_gradient(
            [0.08, 0.64],
            [375., 330.],
            [(0., ice), (1., ice.alpha(0.))],
        ))
        .child(layer().radial_gradient(
            [0.88, 0.05],
            [360., 410.],
            [(0., ice), (0.46, blue), (1., blue.alpha(0.))],
        ))
        .child(layer().radial_gradient(
            [0.57, 0.70],
            [400., 410.],
            [(0., violet), (1., violet.alpha(0.))],
        ))
        .child(
            layer().fill(Color::BLACK.alpha(if setup.step == Step::Welcome {
                0.08
            } else {
                0.55
            })),
        )
        .child(el().absolute(0., 0.).w_full().h(46.).window_drag());
    let mut p = setup.progress;
    if setup.intro() {
        let zoom = p * p;
        let r = 62. + zoom * 92.;
        let fade = (1. - (p - 0.36) / 0.46).clamp(0., 1.);
        root = root.child(
            layer()
                .opacity(fade)
                .fill(Color::BLACK)
                .child(layer().radial_gradient(
                    [0.5, 0.5],
                    [r * 3.5, r * 3.5],
                    [(0., violet), (1., violet.alpha(0.))],
                ))
                .child(layer().radial_gradient(
                    [0.5, 0.5],
                    [r * 4., r * 0.23],
                    [(0., WHITE), (0.32, ice), (1., blue.alpha(0.))],
                ))
                .child(layer().radial_gradient(
                    [0.5, 0.5],
                    [r * 1.6, r * 1.6],
                    [
                        (0., Color::BLACK),
                        (0.58, Color::BLACK),
                        (0.62, WHITE),
                        (0.66, ice),
                        (0.74, blue.alpha(0.68)),
                        (1., violet.alpha(0.)),
                    ],
                )),
        );
        p = ((p - 0.58) / 0.42).clamp(0., 1.);
    }
    let body = match setup.step {
        Step::Welcome => col()
            .items_center()
            .gap(32.)
            .child(heading("Welcome to Elaris", 54.))
            .child(
                button("→", false, |s, t| {
                    s.setup_step(Some(Step::Preferences), t)
                })
                .label("Get started")
                .w(58.)
                .fill(Color::BLACK.alpha(0.29)),
            ),
        Step::Preferences => preferences(state),
        Step::Bookmarks => bookmarks(state),
    };
    let remaining = (1. - p).powi(3);
    if !state.reduced_motion() {
        root = root
            .key("onboarding")
            .transition(elaris_ui::Transition::asymmetric(
                elaris_ui::Transition::none(),
                elaris_ui::Transition::opacity(),
            ))
            .hover_motion_within(super::theme::HOVER_ENTER, super::theme::HOVER_EXIT);
    }
    root.child(body.opacity(1. - remaining).offset(0., remaining * 16.))
}
