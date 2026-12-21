//! Measures the scale applied to workspace content in the normal overview.
//!
//! Renders one output with a tiled (optionally fullscreen) window and a sticky PiP
//! window, opens the overview, and prints, for the workspace render box and for every
//! render element:
//!
//! - the workspace tile rectangle on screen (`Monitor::workspaces_render_geo`),
//! - the workspace layout size (`Workspace::view_size`),
//! - the overview zoom,
//! - the element geometry from `Monitor::render_workspaces`, and
//! - the expected window rectangle from the layout: tile position and size times zoom.
//!
//! With `--png OUT`, also saves the rendered frame for visual inspection.
//!
//! Usage: overview-scale-headless [tiled|fullscreen|sticky-pip|no-pip] [--png OUT]

use std::time::Duration;

use anyhow::Context;
use niri::animation::Clock;
use niri::layout::{ActivateWindow, AddWindowTarget, Layout, LayoutElement as _, Options};
use niri::render_helpers::{
    RenderCtx, RenderIntent, RenderTarget, copy_framebuffer, create_texture, resources, shaders,
};
use niri_config::OutputName;
use niri_visual_tests::test_window::TestWindow;
use smithay::backend::egl::ffi::make_sure_egl_is_loaded;
use smithay::backend::egl::native::EGLSurfacelessDisplay;
use smithay::backend::egl::{EGLContext, EGLDisplay};
use smithay::backend::renderer::element::RenderElement;
use smithay::backend::renderer::gles::GlesRenderer;
use smithay::backend::renderer::{Bind, Color32F, ExportMem, Frame, Renderer};
use smithay::output::{Mode, Output, PhysicalProperties, Scale, Subpixel};
use smithay::reexports::gbm::Format as Fourcc;
use smithay::utils::user_data::UserDataMap;
use smithay::utils::{Physical, Rectangle, Size, Transform};

fn render_frame(
    renderer: &mut GlesRenderer,
    size: Size<i32, Physical>,
    output_scale: f64,
    elements: Vec<Box<dyn RenderElement<GlesRenderer>>>,
) -> anyhow::Result<Vec<u8>> {
    let mut texture =
        create_texture(renderer, size, Fourcc::Xrgb8888).context("creating texture")?;
    let mut target = renderer.bind(&mut texture).context("binding texture")?;

    let mut frame = renderer
        .render(&mut target, size, Transform::Normal)
        .context("starting frame")?;

    let rect: Rectangle<i32, Physical> = Rectangle::from_size(size);
    frame
        .clear(Color32F::from([0.15, 0.15, 0.15, 1.]), &[rect])
        .context("clearing frame")?;

    for element in elements.iter().rev() {
        let src = element.src();
        let dst = element.geometry(smithay::utils::Scale::from(output_scale));

        if let Some(mut damage) = rect.intersection(dst) {
            damage.loc -= dst.loc;

            let cache = UserDataMap::new();
            if element.is_framebuffer_effect() {
                element
                    .capture_framebuffer(&mut frame, src, dst, &cache)
                    .context("capture_framebuffer")?;
            }
            element
                .draw(&mut frame, src, dst, &[damage], &[], Some(&cache))
                .context("drawing element")?;
        }
    }

    let _ = frame.finish().context("finishing frame")?;

    let mapping =
        copy_framebuffer(renderer, &target, Fourcc::Xrgb8888).context("copying framebuffer")?;
    let bytes = renderer.map_texture(&mapping).context("mapping texture")?;
    Ok(bytes.to_vec())
}

fn save_png(path: &str, width: u32, height: u32, xrgb: &[u8]) -> anyhow::Result<()> {
    let mut rgba = Vec::with_capacity(xrgb.len());
    for chunk in xrgb.as_chunks::<4>().0 {
        rgba.push(chunk[2]);
        rgba.push(chunk[1]);
        rgba.push(chunk[0]);
        rgba.push(255);
    }

    let file = std::fs::File::create(path)?;
    let w = std::io::BufWriter::new(file);
    let mut encoder = png::Encoder::new(w, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(&rgba)?;
    Ok(())
}

fn main() -> anyhow::Result<()> {
    make_sure_egl_is_loaded().context("loading EGL")?;
    let display = unsafe { EGLDisplay::new(EGLSurfacelessDisplay) }
        .context("creating surfaceless EGL display")?;
    let context = EGLContext::new(&display).context("creating EGL context")?;
    unsafe { context.make_current() }.context("making EGL context current")?;
    let mut renderer = unsafe { GlesRenderer::new(context) }.context("creating GlesRenderer")?;
    resources::init(&mut renderer);
    shaders::init(&mut renderer);
    niri::render_helpers::blend::FrameBlendState::init(&mut renderer);

    let args: Vec<String> = std::env::args().skip(1).collect();
    let scenario = args
        .iter()
        .find(|arg| !arg.starts_with("--"))
        .cloned()
        .unwrap_or_else(|| "tiled".to_owned());
    let png = args
        .iter()
        .position(|arg| arg == "--png")
        .and_then(|idx| args.get(idx + 1))
        .cloned();

    let mut clock = Clock::with_time(Duration::ZERO);

    // The user's output: 2560x1440 logical at fractional scale 1.5, i.e. 3840x2160 physical.
    let output_scale = 1.5;
    let logical_size: Size<i32, smithay::utils::Logical> = Size::from((2560, 1440));
    let physical_size: Size<i32, Physical> = Size::from((3840, 2160));
    let _ = logical_size;

    let output = Output::new(
        String::new(),
        PhysicalProperties {
            size: Size::from((physical_size.w, physical_size.h)),
            subpixel: Subpixel::Unknown,
            make: String::new(),
            model: String::new(),
            serial_number: String::new(),
        },
    );
    output.change_current_state(
        Some(Mode {
            size: physical_size,
            refresh: 60000,
        }),
        None,
        Some(Scale::Fractional(output_scale)),
        None,
    );
    output.user_data().insert_if_missing(|| OutputName {
        connector: String::new(),
        make: None,
        model: None,
        serial: None,
    });

    let options = Options::default();
    let mut layout = Layout::<TestWindow>::with_options(clock.clone(), options);
    layout.add_output(output.clone(), None, false);

    // A big tiled window, roughly a browser.
    let mut window = TestWindow::freeform(1);
    window.set_color([0.15, 0.64, 0.41, 1.]);
    {
        let ws = layout.active_workspace().unwrap();
        let size = Size::from((2000, 1300));
        let (min, max) = (window.min_size(), window.max_size());
        let _ = ws.new_window_size(None, None, false, window.rules(), (min, max));
        window.request_size(size, niri::layout::SizingMode::Normal, None, None);
    }
    window.communicate();
    layout.add_window(
        window.clone(),
        AddWindowTarget::Auto,
        None,
        None,
        false,
        false,
        ActivateWindow::Yes,
    );

    // A sticky PiP window, shown in the strip.
    let mut pip = TestWindow::freeform(2);
    pip.set_color([0.88, 0.11, 0.14, 1.]);
    pip.request_size(
        Size::from((320, 180)),
        niri::layout::SizingMode::Normal,
        None,
        None,
    );
    pip.communicate();
    layout.add_window(
        pip.clone(),
        AddWindowTarget::Auto,
        None,
        None,
        false,
        true,
        ActivateWindow::Yes,
    );
    if scenario != "no-pip" {
        layout.toggle_window_sticky(Some(&2));
    }

    if scenario == "fullscreen" || scenario == "fullscreen-no-pip" {
        layout.set_fullscreen(&1, true);
    }

    // Settle window configuration.
    for _ in 0..10 {
        for win in [&window, &pip] {
            if win.communicate() {
                layout.update_window(win.id(), None);
            }
        }
        layout.advance_animations();
    }

    layout.toggle_overview();
    clock.set_complete_instantly(true);
    // Let the overview resize animation run to completion too: the windows get reconfigured
    // to the area the sticky strip leaves them.
    for _ in 0..10 {
        layout.advance_animations();
        for win in [&window, &pip] {
            if win.communicate() {
                layout.update_window(win.id(), None);
            }
        }
        layout.update_render_elements(Some(&output));
    }
    clock.set_complete_instantly(false);

    let mon = layout.active_monitor_ref().unwrap();
    let zoom = mon.overview_zoom();
    let working_area = mon.working_area();
    let effective = {
        // effective_view_rect is pub(super); recompute what it means from the public
        // pieces we can see: working area, strip and zoomed workspace box.
        working_area
    };
    eprintln!("scenario: {scenario}");
    eprintln!("output logical size: {logical_size:?}, fractional scale {output_scale}");
    eprintln!("zoom: {zoom}");
    eprintln!("working area: {working_area:?}");
    if let Some(strip) = mon.sticky_strip_rect() {
        eprintln!("sticky strip: {strip:?}");
    }
    for (idx, geo) in mon.workspaces_render_geo().enumerate() {
        eprintln!("workspace {idx} render geo: {geo:?}");
        eprintln!(
            "  geo / zoom = {:?}",
            Size::<f64, smithay::utils::Logical>::from((geo.size.w / zoom, geo.size.h / zoom))
        );
    }
    let ws = layout.active_workspace().unwrap();
    eprintln!("active workspace view size: {:?}", ws.view_size());
    eprintln!("active workspace working area: {:?}", ws.working_area());
    for (tile, pos, _) in ws.tiles_with_render_positions() {
        eprintln!(
            "  tile {:?} at {:?} size {:?} (workspace coords) -> on screen at zoom: pos {:?} size {:?}",
            tile.window().id(),
            pos,
            tile.tile_size(),
            pos.upscale(zoom),
            tile.tile_size().upscale(zoom),
        );
    }

    let mut elements = Vec::new();
    let ctx = RenderCtx {
        renderer: &mut renderer,
        target: RenderTarget::Output,
        intent: RenderIntent::Normal,
        xray: None,
        shader_time: 0.0,
    };
    mon.render_workspaces(ctx, true, &mut |elem| {
        elements.push(Box::new(elem) as Box<dyn RenderElement<GlesRenderer>>);
    });

    eprintln!("rendered {} elements:", elements.len());
    for (idx, elem) in elements.iter().enumerate() {
        let geo = elem.geometry(smithay::utils::Scale::from(output_scale));
        eprintln!(
            "  [{idx}] kind {:?} geometry {:?} size {:?} src {:?}",
            elem.kind(),
            geo.loc,
            geo.size,
            elem.src()
        );
    }

    if let Some(path) = png {
        let bytes = render_frame(&mut renderer, physical_size, output_scale, elements)?;
        save_png(
            &path,
            physical_size.w as u32,
            physical_size.h as u32,
            &bytes,
        )?;
        eprintln!("wrote {path}");
    }

    let _ = effective;
    Ok(())
}
