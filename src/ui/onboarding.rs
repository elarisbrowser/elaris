// SPDX-License-Identifier: GPL-3.0-only

use super::{components, icons, theme};
use crate::app::{
    AppState,
    onboarding::{Setup, Step},
};
use crate::platform::haptics::{self, Haptic};
use elaris_bookmark_import::Source;
use elaris_core::{address::SearchEngine, settings::SidebarSide};
use elaris_ui::{
    Color, El, Pixels, Tx, col, el, icon, row, text,
    tok::{Family, TextStyle, space},
};

const WHITE: Color = Color::WHITE;
const WIDTH: f32 = 416.;
fn color(code: &str) -> Color {
    elaris_ui::color::hex(code).unwrap_or(WHITE)
}
fn ink() -> Color {
    color("#172044")
}
fn accent() -> Color {
    color("#5154e8")
}
fn label(value: &str, size: f32, weight: f32) -> El {
    let style = TextStyle::new(size, weight)
        .family(Family::Named("Allo Variable"))
        .optical_size(size.min(32.));
    text(value.to_owned()).font(style).color(ink())
}
fn heading(title: &str, size: f32) -> El {
    label(title, size, 670.)
}
fn detail(value: &str) -> El {
    label(value, 14., 470.).color(color("#535d7c"))
}

fn control(name: &str, action: impl Fn(&mut AppState, &mut Tx) + 'static) -> El {
    row()
        .key(format!("setup-{name}"))
        .role("button")
        .label(name)
        .focusable(true)
        .focus_ring(2., 3., accent())
        .cursor(elaris_ui::Cursor::Pointer)
        .center()
        .press_brightness(0.9)
        .on_press_tx(move |s: &mut AppState, tx| {
            if s.setup.as_ref().is_none_or(|setup| setup.finishing) {
                return;
            }
            haptics::play(Haptic::Tick);
            #[cfg(target_os = "macos")]
            if let Some(setup) = &s.setup {
                setup.audio.play();
            }
            action(s, tx)
        })
}

fn primary(caption: &str, next: Option<Step>) -> El {
    control(caption, move |s, t| s.setup_step(next, t))
        .gap(space::S3)
        .h(42.)
        .px(21.)
        .radius(21.)
        .fill(ink())
        .hover_fill(color("#333d69"))
        .shadow(4., 10., ink().alpha(0.14))
        .child(label(caption, 15., 600.).color(WHITE))
        .child(icon(&icons::FORWARD, 17.).color(WHITE))
}

fn navigation(back: Step, forward: El) -> El {
    row()
        .w(WIDTH)
        .items_center()
        .justify_between()
        .child(
            control("Back", move |s, t| s.setup_step(Some(back), t))
                .size(42., 42.)
                .radius(21.)
                .fill(WHITE.alpha(0.6))
                .hover_fill(WHITE)
                .child(icon(&icons::BACK, 18.).color(ink())),
        )
        .child(forward)
}

fn planet(width: f32) -> El {
    thread_local! {
        static LOGO:Pixels=elaris_ui::image::svg_rgba(include_bytes!("../../assets/brand-kit/logo/logo-cropped.svg"),384)
        .map(|(w,h,bytes)|Pixels::from_rgba(w,h,bytes)).unwrap_or_else(|_|Pixels::new());
    }
    LOGO.with(|image| {
        el().size(width, width * 779. / 1146.)
            .pixels(image)
            .a11y_hidden()
    })
}

fn layout_option(state: &AppState, side: SidebarSide, name: &str) -> El {
    let active = state.settings.sidebar_side == side;
    let rail = col()
        .w(46.)
        .gap(5.)
        .child(
            row().gap(3.).children(
                ["#fc827b", "#ffc764", "#63d5a1"]
                    .map(|dot| el().size(5., 5.).radius(3.).fill(color(dot))),
            ),
        )
        .children([35., 26., 31.].map(|w| {
            row()
                .gap(4.)
                .items_center()
                .child(el().size(6., 6.).radius(2.).fill(accent().alpha(0.55)))
                .child(el().size(w, 3.).radius(2.).fill(ink().alpha(0.18)))
        }));
    let page = col()
        .size(108., 61.)
        .center()
        .radius(5.)
        .fill(WHITE)
        .gap(6.)
        .child(planet(22.))
        .child(el().size(62., 6.).radius(3.).fill(ink().alpha(0.07)));
    let preview = row()
        .padding(6.)
        .gap(5.)
        .radius(10.)
        .gradient(color("#d6eaff"), color("#dcdafa"))
        .children(if side == SidebarSide::Left {
            [rail, page]
        } else {
            [page, rail]
        });
    let mut mark = el()
        .size(15., 15.)
        .center()
        .radius(8.)
        .border(1., ink().alpha(0.2));
    if active {
        mark = mark
            .fill(accent())
            .child(icon(&icons::CHECK, 11.).color(WHITE));
    }
    control(name, move |s, _| s.set_sidebar_side(side))
        .role("radio")
        .checked(active)
        .radius(16.)
        .size(201., 120.)
        .fill(WHITE.alpha(if active { 0.95 } else { 0.56 }))
        .hover_fill(WHITE)
        .border(
            if active { 2. } else { 1. },
            if active { accent() } else { ink().alpha(0.1) },
        )
        .child(col().items_center().gap(9.).child(preview).child(
            row().items_center().gap(6.).child(mark).child(label(
                &format!("{name} sidebar"),
                14.,
                560.,
            )),
        ))
}

fn preferences(state: &AppState) -> El {
    use SearchEngine::*;
    let mut engines = row()
        .role("radiogroup")
        .label("Search engine")
        .padding(4.)
        .radius(13.)
        .fill(ink().alpha(0.065));
    for engine in [Google, DuckDuckGo, Brave, Bing] {
        let selected = state.settings.search_engine == engine;
        let mut item = control(engine.label(&[]), move |s, _| s.set_search_engine(engine))
            .role("radio")
            .checked(selected)
            .size(102., 32.)
            .radius(10.)
            .hover_fill(WHITE.alpha(0.58));
        if selected {
            item = item.fill(WHITE).shadow(1., 4., ink().alpha(0.13));
        }
        engines = engines.child(item.child(label(
            if engine == Brave {
                "Brave"
            } else {
                engine.label(&[])
            },
            13.,
            if selected { 650. } else { 490. },
        )));
    }
    let on = state.settings.content_blocking.enabled;
    let toggle = control("Content blocking", move |s, tx| {
        if !s.reduced_motion() {
            tx.animated();
            tx.motion(theme::SIDEBAR_TOGGLE);
        }
        s.set_content_blocking(!on)
    })
    .role("switch")
    .checked(on)
    .size(40., 24.)
    .radius(12.)
    .fill(if on { accent() } else { ink().alpha(0.22) })
    .hover_brightness(1.08)
    .child(
        el().size(20., 20.)
            .radius(10.)
            .fill(WHITE)
            .offset(if on { 8. } else { -8. }, 0.),
    );
    col()
        .items_center()
        .min_h(390.)
        .justify_between()
        .gap(space::S2)
        .child(heading("Make Elaris yours", 34.))
        .child(
            row()
                .role("radiogroup")
                .label("Sidebar placement")
                .gap(14.)
                .child(layout_option(state, SidebarSide::Left, "Left"))
                .child(layout_option(state, SidebarSide::Right, "Right")),
        )
        .child(
            col()
                .gap(space::S2)
                .child(label("Search engine", 14., 600.))
                .child(engines),
        )
        .child(
            row()
                .w(WIDTH)
                .items_center()
                .justify_between()
                .child(
                    col()
                        .gap(2.)
                        .child(label("Content blocking", 14., 600.))
                        .child(detail("Block ads and trackers as you browse.")),
                )
                .child(toggle),
        )
        .child(navigation(
            Step::Welcome,
            primary("Continue", Some(Step::Bookmarks)),
        ))
}

fn bookmarks(state: &AppState) -> El {
    let import = &state.bookmark_import;
    let mut list = col().gap(space::S2).items_center();
    if let Some(source) = &import.running {
        list = list.child(detail(&format!("Importing {source}…")));
    } else {
        let sources: Vec<_> = Source::ALL
            .into_iter()
            .filter(|s| import.is_available(*s))
            .collect();
        for group in sources.chunks(2) {
            list = list.child(
                row()
                    .gap(space::S2)
                    .children(group.iter().copied().map(|source| {
                        control(source.label(), move |s, _| s.import_bookmarks_from(source))
                            .size(204., 44.)
                            .px(15.)
                            .radius(12.)
                            .fill(WHITE.alpha(0.8))
                            .hover_fill(WHITE)
                            .justify_between()
                            .label(format!("Import from {}", source.label()))
                            .child(label(source.label(), 15., 580.))
                            .child(icon(&icons::DOWNLOAD, 16.).color(accent()))
                    })),
            );
        }
        list = list.child(
            control("Choose file…", AppState::import_bookmarks_from_file)
                .h(34.)
                .gap(space::S2)
                .child(icon(&icons::FOLDER, 16.).color(accent()))
                .child(label("Choose a bookmarks file…", 14., 560.).color(accent())),
        );
        if let Some(status) = &import.status {
            list = list.child(
                detail(&status.message)
                    .align(elaris_ui::Align::Center)
                    .w(WIDTH)
                    .wrap(),
            );
            if status.needs_disk_access {
                list = list.child(
                    control("Open Full Disk Access", |s, _| {
                        s.open_disk_access_settings()
                    })
                    .child(label("Open Full Disk Access", 14., 600.).color(accent())),
                );
            }
        }
    }
    col()
        .items_center()
        .min_h(390.)
        .justify_between()
        .gap(space::S2)
        .child(
            col()
                .items_center()
                .gap(6.)
                .child(heading("Bring your bookmarks", 34.))
                .child(detail("Import now or come back later in Settings.")),
        )
        .child(list)
        .child(navigation(
            Step::Preferences,
            primary("Start browsing", None),
        ))
}

fn layer() -> El {
    el().pin(Some(0.), Some(0.), Some(0.), Some(0.))
}
fn sky(welcome: bool, scale: f32) -> El {
    let mut root = col()
        .w_full()
        .h_full()
        .center()
        .gradient(color("#cfddff"), color("#f6f7ff"));
    for (center, radii, hex) in [
        ([0.0, 0.86], [500., 450.], "#76b4fb"),
        ([0.94, 1.08], [530., 360.], "#5e5dfb"),
        ([0.56, 0.46], [420., 260.], "#ffffff"),
        ([0.98, 0.03], [265., 300.], "#bbd9fc"),
    ] {
        let c = color(hex);
        root = root.child(layer().radial_gradient(center, radii, [(0., c), (1., c.alpha(0.))]));
    }
    if !welcome {
        root = root.child(layer().fill(WHITE.alpha(0.62)));
    }
    root.child(components::grain::layer(
        true,
        if welcome { 32 } else { 16 },
        scale,
    ))
    .child(el().absolute(0., 0.).w_full().h(42.).window_drag())
}

pub(super) fn view(state: &AppState, setup: &Setup, scale: f32, window: [f32; 2]) -> El {
    let mut root = sky(setup.step == Step::Welcome, scale);
    let mut p = setup.progress;
    if setup.intro() {
        let rise = (1. - (p / 0.48).min(1.)).powi(3);
        let exit = ((p - 0.44) / 0.22).clamp(0., 1.);
        root = root.child(
            layer().center().child(
                planet(124.)
                    .offset(0., 42. * rise - 26. * exit * exit)
                    .opacity((1. - rise) * (1. - exit)),
            ),
        );
        p = ((p - 0.64) / 0.36).clamp(0., 1.);
    }
    let body = match setup.step {
        Step::Welcome => col()
            .items_center()
            .gap(28.)
            .child(heading("Welcome to Elaris", 52.))
            .child(primary("Get started", Some(Step::Preferences))),
        Step::Preferences => preferences(state),
        Step::Bookmarks => bookmarks(state),
    };
    if setup.finishing {
        return curtain(root, body, p, window);
    }
    if !state.reduced_motion() {
        root = root
            .key("onboarding")
            .hover_motion_within(theme::HOVER_ENTER, theme::HOVER_EXIT);
    }
    let remaining = (1. - p).powi(3);
    root.child(body.opacity(1. - remaining).offset(0., remaining * 14.))
}

fn span(p: f32, from: f32, to: f32) -> f32 {
    ((p - from) / (to - from)).clamp(0., 1.)
}

/// Quint ease-out: a quick start that settles slowly.
fn ease_out(t: f32) -> f32 {
    1. - (1. - t).powi(5)
}

/// The exit: the controls lift away while the window grows, then the sky shrinks into a card,
/// as a sheet does before it is dismissed, then rises towards the viewer, blurring as it dissolves
/// over the sharp browser.
fn curtain(sky: El, body: El, p: f32, window: [f32; 2]) -> El {
    let leave = ease_out(span(p, 0., 0.3));
    let lift = ease_out(span(p, 0.36, 0.64));
    let glass = ease_out(span(p, 0.6, 0.97));
    let card = sky
        .child(body.scale(1. + 0.08 * leave).opacity(1. - leave))
        .clip_rounded(theme::SETUP_EXIT_RADIUS * lift)
        .shadow(
            theme::SETUP_EXIT_SHADOW_Y * lift,
            theme::SETUP_EXIT_SHADOW_BLUR * lift,
            Color::BLACK.alpha(0.22 * lift),
        )
        .scale(
            1. - (1. - theme::SETUP_EXIT_SCALE) * lift
                + (theme::SETUP_EXIT_RISE - theme::SETUP_EXIT_SCALE) * glass,
        )
        .blur(theme::SETUP_EXIT_BLUR * glass)
        .opacity(1. - glass);
    el().absolute(0., 0.)
        .w(window[0])
        .h(window[1])
        .key("onboarding")
        .instant_changes()
        .hit()
        .child(card)
}
