//! Tests for isolated element-subtree pixel capture (`Tx::capture_subtree`,
//! `Runtime::capture_subtree_pixels`, `CpuPainter::capture_subtree`, and
//! `Renderer::capture_subtree_pixels`).

use crate::render::cpu_boot::{CpuPainter, Scene, Target};
use crate::{Color, Cx, El, Env, Pixels, Runtime, el, text};

fn pixel_at(rgba: &[u8], w: u32, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * w + x) * 4) as usize;
    [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
}

fn isolated_scene_view(_: &(), _: &mut Cx<()>) -> El {
    // Bright-red root + bright-red sibling behind + positioned blue rounded card with white
    // child badge + bright-green overlapping overlay on top of the card.
    el().w_full()
        .h_full()
        .fill(Color { r: 1.0, g: 0.0, b: 0.0, a: 1.0 })
        .child(
            el().absolute(0.0, 0.0)
                .size(200.0, 120.0)
                .fill(Color { r: 1.0, g: 0.0, b: 0.0, a: 1.0 }),
        )
        .child(
            el().key("card")
                .absolute(50.0, 30.0)
                .size(60.0, 40.0)
                .radius(12.0)
                .fill(Color { r: 0.0, g: 0.0, b: 1.0, a: 1.0 })
                .child(
                    el().absolute(20.0, 15.0)
                        .size(20.0, 10.0)
                        .fill(Color::WHITE),
                ),
        )
        .child(
            el().key("occluder")
                .absolute(45.0, 25.0)
                .size(70.0, 50.0)
                .fill(Color { r: 0.0, g: 1.0, b: 0.0, a: 1.0 }),
        )
}

fn assert_isolated_card_pixels(pixels: &Pixels, scale: u32) {
    let expected_w = 60 * scale;
    let expected_h = 40 * scale;
    assert_eq!(pixels.size(), (expected_w, expected_h));

    let checked = pixels.with_rgba(|w, h, rgba| {
        assert_eq!((w, h), (expected_w, expected_h));
        assert_eq!(rgba.len(), (expected_w * expected_h * 4) as usize);

        // Outer corner outside the 12pt rounded radius must be fully transparent:
        // neither the bright-red background nor the bright-green occluder may leak in.
        assert_eq!(pixel_at(rgba, w, 0, 0), [0, 0, 0, 0], "top-left corner must be transparent");
        assert_eq!(pixel_at(rgba, w, w - 1, 0), [0, 0, 0, 0], "top-right corner must be transparent");
        assert_eq!(pixel_at(rgba, w, 0, h - 1), [0, 0, 0, 0], "bottom-left corner must be transparent");
        assert_eq!(pixel_at(rgba, w, w - 1, h - 1), [0, 0, 0, 0], "bottom-right corner must be transparent");

        // Card interior outside the white child badge must be pure blue (no green occluder!).
        let blue_px = pixel_at(rgba, w, 10 * scale, 20 * scale);
        assert_eq!(blue_px, [0, 0, 255, 255], "card interior should be pure blue");

        // Inner child badge at local (20..40, 15..25) must be pure white.
        let white_px = pixel_at(rgba, w, 30 * scale, 20 * scale);
        assert_eq!(white_px, [255, 255, 255, 255], "child badge should be pure white");

        // No pixel anywhere in the isolated capture may contain red-only background or green-only occluder.
        for p in rgba.as_chunks::<4>().0 {
            if p[3] > 0 {
                let red_only = p[0] > 16 && p[1] < 8 && p[2] < 8;
                let green_only = p[1] > 16 && p[0] < 8 && p[2] < 8;
                assert!(!red_only, "red background leaked into isolated capture: {p:?}");
                assert!(!green_only, "green sibling overlay leaked into isolated capture: {p:?}");
            }
        }
    });
    assert!(checked.is_some(), "captured Pixels must contain RGBA data");
}

#[test]
fn subtree_capture_isolates_keyed_element_at_1x_and_2x() {
    for scale in [1.0f32, 2.0f32] {
        let mut rt = Runtime::new((), isolated_scene_view, (200.0, 120.0), Env::new(true, scale));
        rt.frame(0.0);
        let before_instances = rt.instances.clone();

        let pixels = rt.capture_subtree_pixels("card").expect("card capture must succeed");
        assert_isolated_card_pixels(&pixels, scale as u32);

        // Live frame instances must remain byte-for-byte intact.
        assert_eq!(
            bytemuck::cast_slice::<_, u8>(&rt.instances),
            bytemuck::cast_slice::<_, u8>(&before_instances),
            "subtree capture must not disturb live frame instances"
        );
    }
}

#[test]
fn cpu_painter_capture_subtree_preserves_retained_window_cache() {
    let mut rt = Runtime::new((), isolated_scene_view, (200.0, 120.0), Env::new(true, 1.0));
    rt.frame(0.0);

    let mut painter = CpuPainter::new(2);
    let mut window_buf = vec![0u8; 200 * 120 * 4];
    let scene = Scene::new(&rt.instances, &rt.text.atlas, &rt.images, (200, 120), rt.clear_color());
    let first = painter.paint(&scene, &mut Target::new(&mut window_buf, 200, 120)).unwrap();
    assert!(first.dirty_tiles > 0);

    // Capturing a subtree must work AND leave the retained window tile cache clean.
    let pixels = painter.capture_subtree(&mut rt, "card").expect("CpuPainter subtree capture");
    assert_isolated_card_pixels(&pixels, 1);

    let scene2 = Scene::new(&rt.instances, &rt.text.atlas, &rt.images, (200, 120), rt.clear_color());
    let second = painter.paint(&scene2, &mut Target::new(&mut window_buf, 200, 120)).unwrap();
    assert_eq!(second.dirty_tiles, 0, "subtree capture must not invalidate CpuPainter tile cache");
}

#[test]
fn subtree_capture_errors_on_unbuilt_unmounted_and_zero_sized() {
    let mut rt = Runtime::new(
        (),
        |_, _| {
            el().w_full()
                .h_full()
                .child(el().key("zero").size(0.0, 0.0).fill(Color::WHITE))
                .child(el().key("flat").size(0.0, 24.0).fill(Color::WHITE))
                .child(el().key("ok").size(16.0, 16.0).fill(Color::WHITE))
        },
        (100.0, 100.0),
        Env::new(true, 1.0),
    );

    assert!(rt.capture_subtree_pixels("ok").is_err(), "capture before first frame must Err");

    rt.frame(0.0);
    assert!(rt.capture_subtree_pixels("missing").is_err(), "unmounted key must Err");
    assert!(rt.capture_subtree_pixels("").is_err(), "empty key must Err");
    assert!(rt.capture_subtree_pixels("zero").is_err(), "0x0 element must Err");
    assert!(rt.capture_subtree_pixels("flat").is_err(), "0x24 element must Err");
    assert_eq!(rt.capture_subtree_pixels("ok").unwrap().size(), (16, 16));
}

#[test]
fn tx_capture_subtree_delivers_isolated_pixels_and_errors_next_frame() {
    #[derive(Default)]
    struct App {
        ok_result: Option<Result<Pixels, String>>,
        err_result: Option<Result<Pixels, String>>,
    }

    let mut rt = Runtime::new(
        App::default(),
        |_: &App, _| {
            el().w_full()
                .h_full()
                .fill(Color { r: 1.0, g: 0.0, b: 0.0, a: 1.0 })
                .child(
                    el().key("card")
                        .absolute(50.0, 30.0)
                        .size(60.0, 40.0)
                        .radius(12.0)
                        .fill(Color { r: 0.0, g: 0.0, b: 1.0, a: 1.0 })
                        .child(el().absolute(20.0, 15.0).size(20.0, 10.0).fill(Color::WHITE)),
                )
                .child(
                    el().absolute(45.0, 25.0)
                        .size(70.0, 50.0)
                        .fill(Color { r: 0.0, g: 1.0, b: 0.0, a: 1.0 }),
                )
        },
        (200.0, 120.0),
        Env::new(true, 2.0),
    );

    rt.frame(0.0);

    // Queue both a valid capture and a missing-key capture via Tx::capture_subtree.
    rt.update(|_, tx| {
        tx.capture_subtree("card", |s: &mut App, res, _| {
            s.ok_result = Some(res);
        });
        tx.capture_subtree("nonexistent", |s: &mut App, res, _| {
            s.err_result = Some(res);
        });
    });

    // Frame 1 builds and fulfills the captures; Frame 2 delivers the callbacks.
    rt.frame(0.0);
    assert!(rt.state.ok_result.is_none());
    rt.frame(0.0);

    let ok = rt.state.ok_result.as_ref().expect("ok callback must run");
    let pixels = ok.as_ref().expect("card capture must succeed");
    assert_isolated_card_pixels(pixels, 2);

    let err = rt.state.err_result.as_ref().expect("err callback must run");
    assert!(err.is_err(), "missing key must deliver Err");
}

#[test]
fn subtree_capture_ignores_ancestor_clip_and_ancestor_opacity() {
    // Parent clips to 10x10 and fades to 0.25, yet capturing the 40x30 child yields its full,
    // unfaded, unclipped 40x30 isolated pixels.
    let mut rt = Runtime::new(
        (),
        |_, _| {
            el().w_full().h_full().fill(Color { r: 1.0, g: 0.0, b: 0.0, a: 1.0 }).child(
                el().absolute(20.0, 20.0)
                    .size(10.0, 10.0)
                    .clip_soft(0.0)
                    .opacity(0.25)
                    .child(
                        el().key("item")
                            .size(40.0, 30.0)
                            .fill(Color { r: 0.0, g: 0.0, b: 1.0, a: 1.0 }),
                    ),
            )
        },
        (120.0, 120.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    let pixels = rt.capture_subtree_pixels("item").expect("clipped child capture");
    assert_eq!(pixels.size(), (40, 30));
    pixels.with_rgba(|w, _h, rgba| {
        // Pixel at (35, 25) is well outside the parent's 10x10 clip, yet fully blue and opaque!
        assert_eq!(pixel_at(rgba, w, 35, 25), [0, 0, 255, 255]);
        assert_eq!(pixel_at(rgba, w, 0, 0), [0, 0, 255, 255]);
    });
}

#[test]
fn subtree_capture_preserves_own_opacity_and_straight_alpha() {
    let mut rt = Runtime::new(
        (),
        |_, _| {
            el().w_full().h_full().fill(Color { r: 1.0, g: 0.0, b: 0.0, a: 1.0 }).child(
                el().key("translucent")
                    .absolute(10.0, 10.0)
                    .size(20.0, 20.0)
                    .fill(Color { r: 0.0, g: 0.0, b: 1.0, a: 0.5 }),
            )
        },
        (80.0, 80.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    let pixels = rt.capture_subtree_pixels("translucent").unwrap();
    assert_eq!(pixels.size(), (20, 20));
    pixels.with_rgba(|w, _h, rgba| {
        let p = pixel_at(rgba, w, 10, 10);
        // Straight-alpha RGBA8: RGB stays ~pure blue (255), alpha is ~128, zero red bleed.
        assert_eq!(p[0], 0, "no red bleed");
        assert_eq!(p[1], 0, "no green bleed");
        assert!(p[2] >= 250, "straight-alpha blue channel should stay near 255, got {p:?}");
        assert!(p[3].abs_diff(128) <= 2, "alpha should be ~128, got {p:?}");
    });
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn gpu_renderer_capture_subtree_isolates_keyed_element() {
    use crate::render::{Gpu, OFFSCREEN_FORMAT, Renderer};

    let Some(gpu) = Gpu::test_headless() else { return };
    let mut rt = Runtime::new((), isolated_scene_view, (200.0, 120.0), Env::new(true, 2.0));
    rt.frame(0.0);
    let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);

    let pixels = renderer
        .capture_subtree_pixels(&gpu.device, &gpu.queue, &mut rt, "card")
        .expect("GPU subtree capture must succeed");
    assert_isolated_card_pixels(&pixels, 2);
}

#[cfg(target_os = "macos")]
#[test]
fn native_glass_readiness_controls_each_subtree_independently() {
    fn view(second: &bool, cx: &mut Cx<bool>) -> El {
        let first = cx.native_glass("first", 12, el().size(20.0, 20.0)
            .child(el().size(10.0, 10.0).fill(Color::WHITE)));
        let second = second.then(|| cx.native_glass("second", 12, el().absolute(25.0, 0.0)
            .size(20.0, 20.0).fill(Color::BLACK)));
        el().w_full().h_full().child(first).children(second)
    }

    let mut rt = Runtime::new(true, view, (80.0, 40.0), Env::new(true, 1.0));
    rt.frame(0.0);
    let core = rt.core_mut();
    let first = core.native_glass_node("first").expect("first node");
    let second = core.native_glass_node("second").expect("second node");
    assert_eq!(core.native_glass(), &[("first", 12), ("second", 12)]);
    let fallback = core.instances.clone();
    assert_eq!(fallback.len(), 2);

    core.repaint_hosted_glass(vec![first]);
    assert_eq!(core.instances.len(), 1, "the failed second host still paints");
    let capture = core.prepare_subtree_capture("first").expect("isolated native draw");
    assert_eq!(capture.instances.len(), 1, "hosting does not suppress the isolated draw");
    core.repaint_hosted_glass(vec![first, second]);
    assert!(core.instances.is_empty(), "both ready hosts own their pixels");

    core.repaint_hosted_glass(vec![second]);
    assert_eq!(core.instances.len(), 1, "first host failed and paints immediately");
    core.repaint_hosted_glass(Vec::new());
    assert_eq!(bytemuck::cast_slice::<_, u8>(&core.instances), bytemuck::cast_slice::<_, u8>(&fallback), "teardown restores ordinary paint");

    rt.update(|second, _| *second = false);
    rt.frame(0.0);
    assert_eq!(rt.core().native_glass(), &[("first", 12)]);
    assert!(rt.core().native_glass_node("second").is_none());
}

#[test]
fn hosted_subtree_commands_match_ordinary_paint_at_translated_retina_positions() {
    fn view(_: &(), _cx: &mut Cx<()>) -> El {
        let row = el().key("suggestion").absolute(23.0, 17.0).size(190.0, 48.0)
            .clip_rounded(12.0)
            .child(el().size(190.0, 48.0).radius(12.0)
                .fill(Color { r: 0.72, g: 0.78, b: 0.9, a: 0.35 }))
            .child(el().absolute(8.0, 8.0).size(24.0, 24.0).radius(6.0)
                .fill(Color { r: 0.18, g: 0.42, b: 0.82, a: 1.0 }))
            .child(el().absolute(40.0, 5.0).size(142.0, 18.0).clip_rounded(3.0)
                .child(text("Example suggestion with clipped primary text").color(Color::BLACK)))
            .child(el().absolute(40.0, 25.0).size(120.0, 16.0).clip_rounded(3.0)
                .child(text("example.com/path").color(Color { r: 0.3, g: 0.3, b: 0.3, a: 1.0 })));
        #[cfg(target_os = "macos")]
        let row = _cx.native_glass("suggestion", 12, row);
        el().w_full().h_full().child(row)
    }

    for scale in [1.0, 2.0] {
        let mut rt = Runtime::new((), view, (320.0, 160.0), Env::new(true, scale));
        rt.frame(0.0);
        let ordinary = rt.core().instances.clone();
        let capture = rt.core_mut().prepare_subtree_capture("suggestion").unwrap();
        let mut ordinary_local = ordinary;
        for command in &mut ordinary_local {
            command.translate(-capture.origin_px[0], -capture.origin_px[1]);
        }
        assert_eq!(capture.size, ((190.0 * scale) as u32, (48.0 * scale) as u32));
        assert_eq!(bytemuck::cast_slice::<_, u8>(&capture.instances),
            bytemuck::cast_slice::<_, u8>(&ordinary_local),
            "hosted commands must preserve ordinary paint, clips, and glyph positions at scale {scale}");
    }
}

#[cfg(target_os = "macos")]
#[test]
fn native_glass_capture_uses_native_material_and_parent_pass_keeps_fallback_decoration() {
    fn view(_: &(), cx: &mut Cx<()>) -> El {
        let panel = cx.native_glass(
            "panel",
            12,
            el().size(40.0, 30.0)
                .radius(12.0)
                .fill(Color::WHITE)
                .system_material(crate::SystemMaterial::Glass)
                .border(1.0, Color::BLACK)
                .shadow(0.0, 8.0, Color::BLACK)
                .child(el().size(20.0, 10.0).fill(Color::WHITE)),
        );
        el().w_full().h_full().child(panel)
    }

    let mut rt = Runtime::new((), view, (80.0, 60.0), Env::new(true, 1.0));
    rt.frame(0.0);
    let node = rt.core().native_glass_node("panel").expect("panel node");
    let fallback = rt.core().instances.clone();
    assert!(!fallback.is_empty(), "the parent pass paints the complete fallback");
    assert_eq!(rt.system_materials().len(), 1, "the parent fallback retains its material");

    let capture = rt
        .core_mut()
        .prepare_subtree_capture("panel")
        .expect("glass content capture");
    assert_eq!(capture.instances.len(), 1, "the intentional child highlight remains painted");
    assert_eq!(capture.instances[0].rect[2..], [20.0, 10.0], "child geometry is preserved");

    rt.core_mut().repaint_hosted_glass(vec![node]);
    assert!(rt.core().instances.is_empty(), "a ready host owns the panel pixels");
    assert!(rt.system_materials().is_empty(), "the hosted pass does not stack a second material view");
    rt.core_mut().repaint_hosted_glass(Vec::new());
    assert_eq!(
        bytemuck::cast_slice::<_, u8>(&rt.core().instances),
        bytemuck::cast_slice::<_, u8>(&fallback),
        "a failed host restores the themed fallback",
    );
}
