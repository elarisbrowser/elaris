// SPDX-License-Identifier: GPL-3.0-only

//! Compact native views over the recorder's bounded snapshots.

use elaris_core::settings::Settings;
use elaris_ui::performance::{FrameRecord, Metric, PresentationClassification, RedrawReason};
use elaris_ui::tok::{space, type_};
use elaris_ui::{Align, Cx, El, ScrollSpec, col, el, row, text};
use elaris_ui_kit::{Button, ButtonVariant, Kit, Select, SelectAppearance};

use crate::ui::theme::{self, Theme};

use super::model::{self, GraphPoint};
use super::{GraphMetric, Section, State};

const GRAPH_HEIGHT: f32 = 112.0;
const FRAME_ROW_HEIGHT: f32 = 27.0;

pub(super) fn view(state: &State, cx: &mut Cx<State>) -> El {
    let theme = theme::for_settings(&Settings::default(), cx.system_dark());
    let kit = theme.kit(theme.page);
    let mut overlays = Vec::new();
    col()
        .key("performance-inspector")
        .w_full()
        .h_full()
        .fill(theme.page)
        .child(header(state, &theme, &kit, &mut overlays))
        .child(section_nav(state, &theme, &kit))
        .child(
            col()
                .key("performance-inspector-content-scroll")
                .w_full()
                .grow(1.0)
                .padding(space::S6)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(section_view(state, &theme, &kit)),
        )
        .children(overlays)
}

fn header(state: &State, theme: &Theme, kit: &Kit, overlays: &mut Vec<El>) -> El {
    let title = col()
        .gap(2.0)
        .child(
            text("Performance Inspector")
                .font(type_::TITLE)
                .color(theme.text),
        )
        .child(
            text(recorder_status(state))
                .font(type_::LABEL)
                .color(theme.text_muted),
        );
    let options = state
        .browsers
        .iter()
        .map(|browser| browser.label.as_str())
        .collect::<Vec<_>>();
    let current = state
        .selected_browser()
        .map(|browser| browser.label.as_str());
    let selector = Select::new("performance-window", &options)
        .label("Inspected browser window")
        .placeholder("No browser windows")
        .current(current)
        .appearance(SelectAppearance::Field)
        .width(190.0)
        .open(state.window_selector_open)
        .on_toggle(|state: &mut State| state.window_selector_open = !state.window_selector_open)
        .on_close(|state: &mut State| state.window_selector_open = false)
        .on_choose(|state: &mut State, value: &str, _| {
            state.select_browser(value);
            state.window_selector_open = false;
        })
        .build(kit, overlays);

    let capture = if state
        .selected_browser()
        .is_some_and(|browser| browser.enabled)
    {
        Button::new("Stop recording")
            .variant(ButtonVariant::Neutral)
            .on_press(|state: &mut State| super::stop_capture(state))
            .build(kit)
    } else {
        Button::new("Start recording")
            .variant(ButtonVariant::Submit)
            .disabled(state.selected_browser().is_none())
            .on_press(|state: &mut State| super::start_capture(state))
            .build(kit)
    };
    let pause = if state
        .selected_browser()
        .is_some_and(|browser| browser.enabled && browser.paused)
    {
        Button::new("Resume capture")
            .variant(ButtonVariant::GhostMuted)
            .on_press(|state: &mut State| super::resume_capture(state))
            .build(kit)
    } else {
        Button::new("Pause capture")
            .variant(ButtonVariant::GhostMuted)
            .disabled(
                !state
                    .selected_browser()
                    .is_some_and(|browser| browser.enabled),
            )
            .on_press(|state: &mut State| super::pause_capture(state))
            .build(kit)
    };
    let display = Button::new(if state.display_updates_paused {
        "Resume display"
    } else {
        "Pause display"
    })
    .variant(ButtonVariant::GhostMuted)
    .pressed(state.display_updates_paused)
    .on_press_tx(|state: &mut State, tx| {
        if state.display_updates_paused {
            super::resume_display_updates(state, tx);
        } else {
            state.display_updates_paused = true;
        }
    })
    .build(kit);
    let clear = Button::new("Clear")
        .variant(ButtonVariant::GhostMuted)
        .disabled(state.selected_browser().is_none())
        .on_press(|state: &mut State| super::clear_capture(state))
        .build(kit);
    let export = Button::new("Export…")
        .variant(ButtonVariant::GhostMuted)
        .disabled(state.selected_browser().is_none())
        .on_press_tx(|state: &mut State, tx| super::export(state, tx))
        .build(kit);

    let mut head = col()
        .key("performance-inspector-header")
        .w_full()
        .gap(space::S3)
        .padding(space::S6)
        .border_sides([0.0, 0.0, 0.5, 0.0], theme.separator)
        .child(
            row()
                .w_full()
                .center_y()
                .justify_between()
                .gap(space::S3)
                .child(title)
                .child(selector),
        )
        .child(
            row()
                .w_full()
                .center_y()
                .gap(space::S2)
                .children([capture, pause, display, clear, export]),
        );
    if let Some(status) = &state.status {
        head = head.child(
            text(status)
                .font(type_::LABEL)
                .color(theme.text_muted)
                .role("status"),
        );
    }
    head
}

fn recorder_status(state: &State) -> String {
    match state.selected_browser() {
        Some(browser) if browser.enabled && browser.paused => "Recording paused".to_owned(),
        Some(browser) if browser.enabled => "Recording".to_owned(),
        Some(_) => "Recording stopped".to_owned(),
        None => "No browser window available".to_owned(),
    }
}

fn section_nav(state: &State, theme: &Theme, kit: &Kit) -> El {
    let sections = [
        (Section::Overview, "Overview"),
        (Section::Frames, "Frames"),
        (Section::Invalidation, "Invalidation"),
        (Section::Animations, "Animations"),
        (Section::Resources, "Resources"),
    ];
    row()
        .key("performance-inspector-sections")
        .w_full()
        .gap(space::S1)
        .py(space::S2)
        .px(space::S6)
        .border_sides([0.0, 0.0, 0.5, 0.0], theme.separator)
        .children(sections.into_iter().map(|(section, label)| {
            Button::new(label)
                .variant(if state.section == section {
                    ButtonVariant::GhostMuted
                } else {
                    ButtonVariant::GhostFaint
                })
                .pressed(state.section == section)
                .on_press(move |state: &mut State| state.section = section)
                .build(kit)
        }))
}

fn section_view(state: &State, theme: &Theme, kit: &Kit) -> El {
    match state.section {
        Section::Overview => overview(state, theme),
        Section::Frames => frames(state, theme, kit),
        Section::Invalidation => invalidation(state, theme),
        Section::Animations => animations(state, theme),
        Section::Resources => resources(state, theme, kit),
    }
}

fn overview(state: &State, theme: &Theme) -> El {
    let frames = state.frames();
    let animation_activity = frames
        .last()
        .map(|frame| format!("{} active tracks", frame.animations.active_tracks));
    let presentation = model::presentation_stats(state);
    let classification = presentation_classifications(frames);
    let invalidations = state
        .selected_browser()
        .and_then(|browser| browser.snapshot.windows.first())
        .map(|window| &window.invalidation_statistics);
    let capture_status = state.selected_browser().map_or_else(
        || "Unavailable".to_owned(),
        |browser| {
            if browser.enabled {
                format!("{} frames", frames.len())
            } else {
                format!("{} frames · recording stopped", frames.len())
            }
        },
    );
    let stats = col()
        .key("performance-overview-metrics")
        .w_full()
        .gap(space::S1)
        .children([
            metric_row(
                "Display target rate",
                model::refresh_rate_hz(state).map(|hz| format!("{hz:.2} Hz")),
                theme,
            ),
            metric_row(
                "Target frame budget",
                model::frame_budget_ms(state).map(|ms| model::format_ms(Some(ms))),
                theme,
            ),
            metric_row("CPU frame", stat_label(state, Metric::TotalCpu), theme),
            metric_row("Wall frame", stat_label(state, Metric::TotalWall), theme),
            metric_row(
                "GPU execution",
                stat_label(state, Metric::GpuExecution),
                theme,
            ),
            metric_row(
                "GPU render span",
                stat_label(state, Metric::GpuRenderPass),
                theme,
            ),
            metric_row(
                "Observed active frame rate",
                model::active_render_rate_fps(state).map(|fps| format!("{fps:.1} fps")),
                theme,
            ),
            metric_row(
                "Latest frame-start interval",
                frames
                    .last()
                    .and_then(|frame| model::duration_ms(frame.timings.frame_interval))
                    .map(|ms| model::format_ms(Some(ms))),
                theme,
            ),
            metric_row(
                "Frame scheduling delay",
                stat_label(state, Metric::RequestToProcessing),
                theme,
            ),
            metric_row(
                "Observed presentation cadence",
                stat_label(state, Metric::PresentationInterval),
                theme,
            ),
            metric_row(
                "Presentation target lateness",
                presentation.map(|stats| {
                    format!(
                        "mean {} · p50 {} · p95 {} · p99 {} · n={}",
                        model::format_signed_ms(Some(stats.mean_ms)),
                        model::format_signed_ms(Some(stats.median_ms)),
                        model::format_signed_ms(Some(stats.p95_ms)),
                        model::format_signed_ms(Some(stats.p99_ms)),
                        stats.samples
                    )
                }),
                theme,
            ),
            metric_row("Presentation classifications", classification, theme),
            metric_row("Animation activity", animation_activity, theme),
            metric_row(
                "Redraw frequency",
                invalidations
                    .and_then(|stats| stats.redraw_requests_per_second)
                    .map(|rate| format!("{rate:.2} requests/s")),
                theme,
            ),
            metric_row("Captured frames", Some(capture_status), theme),
        ]);
    col().w_full().gap(space::S3).child(stats).child(
        note(theme, "CPU submission, GPU render-pass execution, and presentation feedback are separate measurements. GPU and presentation values remain unavailable when the backend cannot report them."),
    )
}

fn stat_label(state: &State, metric: Metric) -> Option<String> {
    model::statistics(state, metric).map(|statistics| {
        format!(
            "mean {} · p50 {} · p95 {} · p99 {} · n={}",
            model::format_ms(statistics.mean_ms),
            model::format_ms(statistics.median_ms),
            model::format_ms(statistics.p95_ms),
            model::format_ms(statistics.p99_ms),
            statistics.sample_count,
        )
    })
}

fn animations(state: &State, theme: &Theme) -> El {
    let frames = state.frames();
    let latest = frames.last();
    let sum = |get: fn(&elaris_ui::performance::FrameRecord) -> u32| {
        frames.iter().map(get).map(u64::from).sum::<u64>()
    };
    let active = latest.map(|frame| frame.animations.active_tracks);
    let sources = elaris_ui::MotionSource::ALL.into_iter().filter_map(|source| {
        let mut started = 0u64;
        let mut retargeted = 0u64;
        let mut completed = 0u64;
        let mut cancelled = 0u64;
        let mut active = 0u64;
        let mut hidden = 0u64;
        for frame in frames {
            let stats = frame.animations.sources[source.id() as usize];
            started += u64::from(stats.tracks_started);
            retargeted += u64::from(stats.tracks_retargeted);
            completed += u64::from(stats.tracks_completed);
            cancelled += u64::from(stats.tracks_cancelled);
            active = active.max(u64::from(stats.active_tracks));
            hidden = hidden.max(u64::from(stats.hidden_active_tracks));
        }
        (started + retargeted + completed + cancelled + active > 0).then(|| {
            metric_row(
                source.name(),
                Some(format!("start {started} · retarget {retargeted} · complete {completed} · cancel {cancelled} · active peak {active} · hidden peak {hidden}")),
                theme,
            )
        })
    });
    let rows = col().w_full().gap(space::S1).children([
        metric_row(
            "Active tracks in latest frame",
            active.map(|active| active.to_string()),
            theme,
        ),
        metric_row(
            "Tracks started",
            Some(sum(|frame| frame.animations.tracks_started).to_string()),
            theme,
        ),
        metric_row(
            "Tracks retargeted",
            Some(sum(|frame| frame.animations.tracks_retargeted).to_string()),
            theme,
        ),
        metric_row(
            "Tracks completed",
            Some(sum(|frame| frame.animations.tracks_completed).to_string()),
            theme,
        ),
        metric_row(
            "Tracks cancelled",
            Some(sum(|frame| frame.animations.tracks_cancelled).to_string()),
            theme,
        ),
        metric_row(
            "Animation update time",
            stat_label(state, Metric::AnimationUpdate),
            theme,
        ),
        metric_row(
            "Animation redraw requests",
            Some(
                frames
                    .iter()
                    .map(|frame| {
                        u64::from(frame.invalidations.requests_for(RedrawReason::Animation))
                    })
                    .sum::<u64>()
                    .to_string(),
            ),
            theme,
        ),
    ]);
    col().w_full().gap(space::S3).child(rows)
        .child(section_title("Animation sources · retained frames", theme))
        .children(sources)
        .child(note(theme, "Source activity is counted from retained frames. Hidden-track counts are the peak observed for each source in this capture."))
}

fn invalidation(state: &State, theme: &Theme) -> El {
    let frames = state.frames();
    let stats = state
        .selected_browser()
        .and_then(|browser| browser.snapshot.windows.first())
        .map(|window| &window.invalidation_statistics);
    let rows = col().w_full().gap(space::S1).children([
        metric_row(
            "Observed active render rate",
            model::active_render_rate_fps(state).map(|fps| format!("{fps:.1} fps")),
            theme,
        ),
        metric_row("Recorded frames", Some(frames.len().to_string()), theme),
        metric_row(
            "Invalidation frequency",
            stats
                .and_then(|stats| stats.redraw_requests_per_second)
                .map(|rate| format!("{rate:.2} requests/s")),
            theme,
        ),
        metric_row(
            "Total requests",
            stats.map(|stats| stats.total_requests.to_string()),
            theme,
        ),
        metric_row(
            "Coalesced requests",
            stats.map(|stats| stats.coalesced_requests.to_string()),
            theme,
        ),
        metric_row(
            "Layout / paint requests",
            stats.map(|stats| format!("{} / {}", stats.layout_requests, stats.paint_requests)),
            theme,
        ),
        metric_row(
            "External surface requests",
            stats.map(|stats| stats.external_surface_requests.to_string()),
            theme,
        ),
        metric_row(
            "Frames with / without active tracks",
            stats.map(|stats| {
                format!(
                    "{} / {}",
                    stats.frames_with_active_tracks, stats.frames_without_active_tracks
                )
            }),
            theme,
        ),
        metric_row(
            "Requests on active / idle frames",
            stats.map(|stats| {
                format!(
                    "{} / {}",
                    stats.requests_on_frames_with_active_tracks,
                    stats.requests_on_frames_without_active_tracks
                )
            }),
            theme,
        ),
    ]);
    let causes = stats
        .into_iter()
        .flat_map(|stats| stats.causes.iter())
        .filter(|cause| cause.requests > 0)
        .map(|cause| {
            metric_row(
                cause.reason.name(),
                Some(format!(
                    "{} requests · {} frames · {}",
                    cause.requests,
                    cause.frames,
                    cause.requests_per_second.map_or_else(
                        || "rate unavailable".to_owned(),
                        |rate| format!("{rate:.2}/s")
                    )
                )),
                theme,
            )
        });
    col().w_full().gap(space::S3).child(rows)
        .child(section_title("Request causes · retained frames", theme))
        .children(causes)
        .child(note(theme, "Cause counts describe Elaris UI redraw requests. External surface updates are tracked separately from browser-chrome paint."))
}

fn resources(state: &State, theme: &Theme, kit: &Kit) -> El {
    let retained = state
        .selected_browser()
        .map(|browser| format_bytes(browser.snapshot.retained_frame_bytes));
    let browser = state.selected_browser();
    let gpu = browser.map(|browser| browser.snapshot.gpu_resources);
    let enabled = browser.is_some_and(|browser| browser.snapshot.gpu_diagnostics_enabled);
    let backend = browser
        .and_then(|browser| browser.snapshot.rendering_backend)
        .map(str::to_owned)
        .or_else(|| {
            Some(
                if enabled {
                    "Waiting for a sample"
                } else {
                    "Disabled"
                }
                .to_owned(),
            )
        });
    let supported = gpu.and_then(|stats| stats.supported);
    let current = gpu.and_then(|stats| stats.current);
    let peak = gpu.and_then(|stats| stats.peak);
    let unavailable = if !enabled {
        Some("Disabled".to_owned())
    } else {
        match supported {
            Some(true) => None,
            Some(false) => Some("Unavailable on this backend".to_owned()),
            None => Some("Waiting for a sample".to_owned()),
        }
    };
    let latest_layer = state.frames().last().and_then(|frame| frame.layer_targets);
    let resource_value =
        |counts: Option<elaris_ui::performance::GpuResourceCounts>,
         get: fn(elaris_ui::performance::GpuResourceCounts) -> u64| {
            if let Some(message) = &unavailable {
                Some(message.clone())
            } else {
                counts.map(|counts| get(counts).to_string())
            }
        };
    let layer_value = |get: fn(elaris_ui::performance::LayerTargetStatistics) -> u64| {
        if let Some(message) = &unavailable {
            Some(message.clone())
        } else {
            latest_layer.map(|stats| get(stats).to_string())
        }
    };
    let alloc_release = if let Some(message) = &unavailable {
        Some(message.clone())
    } else {
        gpu.map(|stats| {
            format!(
                "{} / {} sampled net changes",
                stats.sampled_allocations.textures + stats.sampled_allocations.buffers,
                stats.sampled_releases.textures + stats.sampled_releases.buffers
            )
        })
    };
    let supported_metric_value = |supported: Option<bool>, value: Option<u64>| {
        if let Some(message) = &unavailable {
            Some(message.clone())
        } else {
            match supported {
                Some(true) => value.map(|value| value.to_string()),
                Some(false) => Some("Unavailable on this backend".to_owned()),
                None => Some("Waiting for a sample".to_owned()),
            }
        }
    };
    let estimated_bytes = |counts: Option<elaris_ui::performance::GpuResourceCounts>| {
        if let Some(message) = &unavailable {
            Some(message.clone())
        } else {
            match gpu.and_then(|stats| stats.estimated_bytes_supported) {
                Some(true) => counts.map(|counts| format_bytes_u64(counts.estimated_tracked_bytes)),
                Some(false) => Some("Unavailable on this backend".to_owned()),
                None => Some("Waiting for a sample".to_owned()),
            }
        }
    };
    let memory_allocations = supported_metric_value(
        gpu.and_then(|stats| stats.memory_allocation_count_supported),
        current.map(|counts| counts.memory_allocations),
    );
    let rows = col().w_full().gap(space::S1).children([
        metric_row("Rendering backend", backend, theme),
        metric_row("Recorder frame-history storage", retained, theme),
        metric_row(
            "Shared-device textures",
            resource_value(current, |counts| counts.textures),
            theme,
        ),
        metric_row(
            "Shared-device buffers",
            resource_value(current, |counts| counts.buffers),
            theme,
        ),
        metric_row(
            "Render pipelines",
            resource_value(current, |counts| counts.render_pipelines),
            theme,
        ),
        metric_row("GPU memory allocations", memory_allocations, theme),
        metric_row(
            "Window layer targets",
            layer_value(|stats| stats.live_targets),
            theme,
        ),
        metric_row(
            "Layer-target bytes",
            latest_layer
                .filter(|_| unavailable.is_none())
                .map(|stats| format_bytes_u64(stats.estimated_tracked_bytes))
                .or_else(|| unavailable.clone()),
            theme,
        ),
        metric_row(
            "Layer-target peak",
            latest_layer
                .filter(|_| unavailable.is_none())
                .map(|stats| {
                    format!(
                        "{} · {}",
                        stats.peak_live_targets,
                        format_bytes_u64(stats.peak_estimated_tracked_bytes)
                    )
                })
                .or_else(|| unavailable.clone()),
            theme,
        ),
        metric_row(
            "Layer allocations / releases / reuses",
            latest_layer
                .map(|stats| {
                    format!(
                        "{} / {} / {}",
                        stats.allocations, stats.releases, stats.reuses
                    )
                })
                .or_else(|| unavailable.clone()),
            theme,
        ),
        metric_row("Shared texture/buffer changes", alloc_release, theme),
        metric_row(
            "Estimated shared-device bytes",
            estimated_bytes(current),
            theme,
        ),
        metric_row("Peak shared-device bytes", estimated_bytes(peak), theme),
        metric_row(
            "Glyph atlases and image caches",
            unavailable
                .clone()
                .or_else(|| Some("Included in shared texture counts; not separated".to_owned())),
            theme,
        ),
        metric_row(
            "Backend resource samples",
            if let Some(message) = &unavailable {
                Some(message.clone())
            } else {
                gpu.map(|stats| stats.sample_count.to_string())
            },
            theme,
        ),
    ]);
    let control = Button::new(if enabled {
        "Disable GPU diagnostics"
    } else {
        "Enable GPU diagnostics"
    })
    .variant(ButtonVariant::GhostMuted)
    .disabled(browser.is_none())
    .on_press(|state: &mut State| super::toggle_gpu_diagnostics(state))
    .build(kit);
    col().w_full().gap(space::S3).child(control).child(rows).child(note(
        theme,
        "Shared-device counters include Elaris UI resources and wgpu import wrappers but do not identify physical residency or ownership by subsystem. External Ladybird surface allocations are not counted as Elaris-owned memory; atlases and image caches are not split out.",
    ))
}

fn format_bytes(bytes: usize) -> String {
    const KIB: f64 = 1024.0;
    if bytes < 1024 {
        format!("{bytes} B")
    } else {
        format!("{:.1} KiB", bytes as f64 / KIB)
    }
}

fn format_bytes_u64(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    if bytes < 1024 {
        format!("{bytes} B")
    } else {
        format!("{:.1} KiB", bytes as f64 / KIB)
    }
}

fn presentation_classifications(frames: &[FrameRecord]) -> Option<String> {
    let mut counts = [0usize; 4];
    for classification in frames
        .iter()
        .filter_map(|frame| frame.presentation.classification)
    {
        counts[match classification {
            PresentationClassification::OnTime => 0,
            PresentationClassification::LateWithinRefresh => 1,
            PresentationClassification::LateOneOrMoreRefreshes => 2,
            _ => 3,
        }] += 1;
    }
    let samples = counts.iter().sum::<usize>();
    (samples > 0).then(|| {
        format!(
            "on time {} · <1 refresh late {} · ≥1 refresh late {} · other {} · n={samples}",
            counts[0], counts[1], counts[2], counts[3]
        )
    })
}

fn frames(state: &State, theme: &Theme, kit: &Kit) -> El {
    let controls = row().w_full().center_y().gap(space::S1).children([
        graph_metric_button(state, kit, GraphMetric::Cpu, "CPU"),
        graph_metric_button(state, kit, GraphMetric::Wall, "Wall"),
        graph_metric_button(state, kit, GraphMetric::GpuExecution, "GPU execution"),
        graph_metric_button(state, kit, GraphMetric::GpuRenderPass, "GPU pass"),
    ]);
    let graph = model::frame_graph(state, state.graph_metric);
    let chart = graph_view(state, &graph.points, graph.scale_ms, theme);
    let list = frame_list(state, theme);
    col()
        .w_full()
        .gap(space::S3)
        .child(
            row()
                .w_full()
                .center_y()
                .justify_between()
                .child(section_title("Frame history", theme))
                .child(controls),
        )
        .child(chart)
        .child(frame_detail(state, theme))
        .child(section_title("Captured frames", theme))
        .child(list)
}

fn graph_metric_button(state: &State, kit: &Kit, metric: GraphMetric, label: &'static str) -> El {
    Button::new(label)
        .variant(if state.graph_metric == metric {
            ButtonVariant::GhostMuted
        } else {
            ButtonVariant::GhostFaint
        })
        .pressed(state.graph_metric == metric)
        .on_press(move |state: &mut State| state.graph_metric = metric)
        .build(kit)
}

fn graph_view(state: &State, points: &[GraphPoint], scale_ms: Option<f64>, theme: &Theme) -> El {
    let Some(scale_ms) = scale_ms.filter(|_| points.iter().any(|point| point.value_ms.is_some()))
    else {
        let message = if state.frames().is_empty() {
            "No frame measurements captured"
        } else {
            match state.graph_metric {
                GraphMetric::GpuExecution => match state.selected_browser().map(|browser| {
                    (
                        browser.snapshot.gpu_diagnostics_enabled,
                        browser.snapshot.gpu_execution_timing_supported,
                    )
                }) {
                    Some((false, _)) => "GPU diagnostics are disabled for this capture",
                    Some((true, Some(false))) => {
                        "GPU command-buffer timestamps are unsupported by this backend"
                    }
                    Some((true, Some(true))) => {
                        "No GPU command-buffer samples completed in this capture"
                    }
                    _ => {
                        "GPU command-buffer timing capability is unknown until a frame is recorded"
                    }
                },
                GraphMetric::GpuRenderPass => match state.selected_browser().map(|browser| {
                    (
                        browser.snapshot.gpu_diagnostics_enabled,
                        browser.snapshot.gpu_timing_supported,
                    )
                }) {
                    Some((false, _)) => "GPU diagnostics are disabled for this capture",
                    Some((true, Some(false))) => {
                        "GPU render-pass timestamps are unsupported by this backend"
                    }
                    Some((true, Some(true))) => {
                        "No GPU render-pass samples completed in this capture"
                    }
                    _ => "GPU render-pass timing capability is unknown until a frame is recorded",
                },
                GraphMetric::Cpu | GraphMetric::Wall => {
                    "Selected frame timing is unavailable in this capture"
                }
            }
        };
        return col()
            .w_full()
            .h(GRAPH_HEIGHT)
            .center_y()
            .child(text(message).font(type_::LABEL).color(theme.text_muted));
    };
    let scale = scale_ms as f32;
    let bars = row()
        .key("performance-frame-graph")
        .w_full()
        .h(GRAPH_HEIGHT)
        .gap(1.0)
        .border_sides([0.0, 0.0, 0.5, 0.0], theme.separator)
        .children(points.iter().map(|point| graph_column(point, scale, theme)));
    col().w_full().gap(space::S2).child(bars).child(
        row().w_full().justify_between().children([
            text(format!("0–{scale_ms:.2} ms"))
                .font(type_::MONO_CAPTION.mono())
                .color(theme.text_muted),
            text(format!(
                "{} samples · target per frame",
                state.frames().len()
            ))
            .font(type_::LABEL)
            .color(theme.text_muted),
        ]),
    )
}

fn graph_column(point: &GraphPoint, scale_ms: f32, theme: &Theme) -> El {
    let selected = point.selected;
    let value = point
        .value_ms
        .map(|ms| ((ms as f32 / scale_ms) * GRAPH_HEIGHT).clamp(1.0, GRAPH_HEIGHT));
    let target_y = point
        .target_ms
        .map(|ms| GRAPH_HEIGHT - ((ms as f32 / scale_ms) * GRAPH_HEIGHT).clamp(0.0, GRAPH_HEIGHT));
    let selected_id = point.frame_id;
    let color = if point.expensive {
        theme.danger
    } else {
        theme.accent
    };
    let content = el().w_full().h_full().children(
        [
            target_y.map(|y| {
                el().absolute(0.0, y)
                    .w_full()
                    .h(1.0)
                    .fill(theme.text_muted.alpha(0.65))
            }),
            value.map(|height| {
                el().absolute(0.0, GRAPH_HEIGHT - height)
                    .w_full()
                    .h(height)
                    .fill(color)
            }),
        ]
        .into_iter()
        .flatten(),
    );
    col()
        .key(format!("frame-graph-{}", point.frame_id.value()))
        .grow(1.0)
        .h(GRAPH_HEIGHT)
        .fill(if selected {
            theme.selection.alpha(0.45)
        } else {
            theme.window
        })
        .child(content)
        .help(format!(
            "Frame {} · {} · target {}",
            point.frame_id.value(),
            model::format_ms(point.value_ms),
            model::format_ms(point.target_ms)
        ))
        .on_press(move |state: &mut State| state.select_frame(selected_id))
}

fn frame_list(state: &State, theme: &Theme) -> El {
    let frames = state.frames();
    let row_theme = FrameRowTheme {
        text: theme.text,
        muted: theme.text_muted,
        selection: theme.selection,
        window: theme.window,
    };
    let rows = col()
        .key("performance-frame-rows")
        .w_full()
        .growth(elaris_ui::GrowthSpec::default())
        .virtual_rows(
            frames.len(),
            FRAME_ROW_HEIGHT,
            |state: &State, index| state.frames()[index].frame_id.value().to_string().into(),
            move |state: &State, index| {
                let frame = state.frames()[index];
                frame_row(
                    &frame,
                    state.selected_frame == Some(frame.frame_id),
                    row_theme,
                )
            },
        );
    let columns = row()
        .w_full()
        .h(FRAME_ROW_HEIGHT)
        .center_y()
        .gap(space::S3)
        .children([
            text("Frame")
                .w(70.0)
                .font(type_::LABEL)
                .color(theme.text_muted),
            text("CPU")
                .w(92.0)
                .font(type_::LABEL)
                .color(theme.text_muted),
            text("Wall")
                .w(92.0)
                .font(type_::LABEL)
                .color(theme.text_muted),
            text("Target")
                .grow(1.0)
                .font(type_::LABEL)
                .color(theme.text_muted),
        ]);
    col().w_full().gap(space::S1).child(columns).child(
        col()
            .key("performance-frame-list-scroll")
            .w_full()
            .h(220.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(if frames.is_empty() {
                col().w_full().padding(space::S3).child(
                    text("No frames in this capture")
                        .font(type_::LABEL)
                        .color(theme.text_muted),
                )
            } else {
                rows
            }),
    )
}

#[derive(Clone, Copy)]
struct FrameRowTheme {
    text: elaris_ui::Color,
    muted: elaris_ui::Color,
    selection: elaris_ui::Color,
    window: elaris_ui::Color,
}

fn frame_row(frame: &FrameRecord, selected: bool, theme: FrameRowTheme) -> El {
    let id = frame.frame_id;
    let values = row()
        .w_full()
        .h(FRAME_ROW_HEIGHT)
        .center_y()
        .gap(space::S3)
        .py(space::S1)
        .px(space::S2)
        .fill(if selected {
            theme.selection.alpha(0.35)
        } else {
            theme.window
        })
        .children([
            text(model::frame_id_label(frame))
                .w(70.0)
                .font(type_::MONO_CAPTION.mono())
                .color(theme.text),
            text(model::format_ms(model::duration_ms(
                frame.timings.total_cpu,
            )))
            .w(92.0)
            .font(type_::MONO_CAPTION.mono())
            .color(theme.text),
            text(model::format_ms(model::duration_ms(
                frame.timings.total_wall,
            )))
            .w(92.0)
            .font(type_::MONO_CAPTION.mono())
            .color(theme.text),
            text(model::format_ms(
                frame
                    .refresh_interval
                    .map(|interval| interval.as_secs_f64() * 1000.0),
            ))
            .grow(1.0)
            .font(type_::MONO_CAPTION.mono())
            .color(theme.muted),
        ]);
    el().w_full()
        .h(FRAME_ROW_HEIGHT)
        .on_press(move |state: &mut State| state.select_frame(id))
        .child(values)
}

fn frame_detail(state: &State, theme: &Theme) -> El {
    let Some(frame) = model::selected_frame(state) else {
        if let Some(selected) = state.selected_frame {
            return note(
                theme,
                &format!(
                    "Frame {} was evicted from the bounded 600-frame history.",
                    selected.value()
                ),
            );
        }
        return note(
            theme,
            "Select a graph sample or frame row to inspect its timing details.",
        );
    };
    let stages = frame.stages;
    let metrics = col().w_full().gap(space::S1).children([
        metric_row("Frame", Some(model::frame_id_label(frame)), theme),
        metric_row(
            "CPU frame",
            model::duration_ms(frame.timings.total_cpu).map(|ms| model::format_ms(Some(ms))),
            theme,
        ),
        metric_row(
            "Wall frame",
            model::duration_ms(frame.timings.total_wall).map(|ms| model::format_ms(Some(ms))),
            theme,
        ),
        metric_row(
            "Target budget",
            frame
                .refresh_interval
                .map(|interval| model::format_ms(Some(interval.as_secs_f64() * 1000.0))),
            theme,
        ),
        metric_row(
            "Request-to-processing delay",
            model::duration_ms(frame.timings.request_to_processing)
                .map(|ms| model::format_ms(Some(ms))),
            theme,
        ),
        metric_row(
            "Drawable acquisition",
            model::duration_ms(frame.timings.acquire).map(|ms| model::format_ms(Some(ms))),
            theme,
        ),
        metric_row(
            "Submission (CPU)",
            model::duration_ms(frame.timings.gpu_submit).map(|ms| model::format_ms(Some(ms))),
            theme,
        ),
        metric_row(
            "GPU execution",
            model::duration_ms(frame.gpu_execution).map(|ms| model::format_ms(Some(ms))),
            theme,
        ),
        metric_row(
            "GPU render pass",
            model::duration_ms(frame.gpu_render_pass).map(|ms| model::format_ms(Some(ms))),
            theme,
        ),
        metric_row(
            "Redraw requests / coalesced",
            Some(format!(
                "{} / {}",
                frame.invalidations.total_requests, frame.invalidations.coalesced_requests
            )),
            theme,
        ),
        metric_row(
            "Active animation tracks",
            Some(frame.animations.active_tracks.to_string()),
            theme,
        ),
        metric_row(
            "Animation tracks started / retargeted / completed / cancelled",
            Some(format!(
                "{} / {} / {} / {}",
                frame.animations.tracks_started,
                frame.animations.tracks_retargeted,
                frame.animations.tracks_completed,
                frame.animations.tracks_cancelled
            )),
            theme,
        ),
        metric_row(
            "Presentation classification",
            frame.presentation.classification.map(|classification| {
                match classification {
                    PresentationClassification::OnTime => "On time",
                    PresentationClassification::LateWithinRefresh => "Late within one refresh",
                    PresentationClassification::LateOneOrMoreRefreshes => {
                        "At least one refresh late"
                    }
                    _ => "Other classification",
                }
                .to_owned()
            }),
            theme,
        ),
        metric_row(
            "Presentation target",
            model::timestamp_offset_ms(frame.presentation.target, frame.started.as_nanos())
                .map(|ms| model::format_signed_ms(Some(ms))),
            theme,
        ),
        metric_row(
            "Presentation feedback",
            model::timestamp_offset_ms(frame.presentation.presented, frame.started.as_nanos())
                .map(|ms| model::format_signed_ms(Some(ms))),
            theme,
        ),
        metric_row(
            "Animation active",
            Some(
                if frame.counters.animating {
                    "Yes"
                } else {
                    "No"
                }
                .to_owned(),
            ),
            theme,
        ),
        metric_row(
            "Rendering counters",
            Some(format!(
                "{} nodes · {} shaped · {} instances",
                frame.counters.nodes, frame.counters.shaped, frame.counters.instances
            )),
            theme,
        ),
    ]);
    let stage_rows = [
        ("Update", frame.timings.update),
        ("View", stages.view.map(|stage| stage.wall)),
        ("Commit", stages.commit.map(|stage| stage.wall)),
        ("Layout", stages.layout.map(|stage| stage.wall)),
        ("Text", stages.text.map(|stage| stage.wall)),
        ("Paint", stages.paint.map(|stage| stage.wall)),
        ("Apply", stages.apply.map(|stage| stage.wall)),
        ("Render prepare", frame.timings.render_prepare),
        ("Encode", frame.timings.encode),
        ("Present path", frame.timings.present_path),
    ];
    let stage_table = col()
        .w_full()
        .gap(space::S1)
        .children(stage_rows.into_iter().map(|(label, value)| {
            metric_row(
                label,
                model::duration_ms(value).map(|ms| model::format_ms(Some(ms))),
                theme,
            )
        }));
    col()
        .key("performance-frame-detail")
        .w_full()
        .gap(space::S2)
        .child(section_title("Selected frame", theme))
        .child(metrics)
        .child(section_title("Pipeline stages · wall time", theme))
        .child(stage_table)
        .child(note(theme, "Pipeline stages can overlap or include nested work (for example, commit includes view and layout). Do not add stage durations to estimate the frame total."))
}

fn metric_row(label: &str, value: Option<String>, theme: &Theme) -> El {
    row()
        .w_full()
        .min_h(25.0)
        .center_y()
        .gap(space::S3)
        .border_sides([0.0, 0.0, 0.5, 0.0], theme.separator)
        .child(
            text(label)
                .grow(1.0)
                .font(type_::LABEL)
                .color(theme.text_muted),
        )
        .child(
            text(value.unwrap_or_else(|| "Unavailable".to_owned()))
                .min_w(190.0)
                .align(Align::End)
                .font(type_::MONO_CAPTION.mono())
                .color(theme.text),
        )
}

fn section_title(label: &str, theme: &Theme) -> El {
    text(label).font(type_::TITLE).color(theme.text)
}

fn note(theme: &Theme, message: &str) -> El {
    el().w_full()
        .padding(space::S3)
        .fill(theme.window)
        .border(0.5, theme.separator)
        .radius(space::S2)
        .child(
            text(message)
                .font(type_::LABEL)
                .color(theme.text_muted)
                .wrap()
                .w_full(),
        )
}
