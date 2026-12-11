use niri_config::Config;
use smithay::backend::input::{AxisSource, InputEvent, InputTime};
use smithay::utils::{Logical, Point};
use wayland_client::protocol::wl_surface::WlSurface;

use super::*;
use crate::niri::RedrawState;
use crate::tests::client::ClientId;
use crate::tests::test_input_backend::{TestInputBackend, TestPointerAxisEvent};

fn add_window(f: &mut Fixture, id: ClientId) -> WlSurface {
    let window = f.client(id).create_window();
    let surface = window.surface.clone();
    window.commit();
    f.roundtrip(id);

    let window = f.client(id).window(&surface);
    window.attach_new_buffer();
    window.set_size(200, 200);
    window.ack_last_and_commit();
    f.double_roundtrip(id);

    surface
}

/// One sticky window in an open overview with the sticky strip enabled.
fn set_up() -> Fixture {
    let config = Config::parse_mem(
        r##"
        overview {
            sticky-strip {
                on
            }
        }
        "##,
    )
    .unwrap();
    let mut f = Fixture::with_config(config);
    f.add_output(1, (1920, 1080));
    let id = f.add_client();
    add_window(&mut f, id);

    let window = f
        .niri()
        .layout
        .windows()
        .next()
        .map(|(_, mapped)| mapped.window.clone())
        .unwrap();
    f.niri().layout.toggle_window_sticky(Some(&window));
    assert!(f.niri().layout.open_overview());
    f.niri_complete_animations();
    f.roundtrip(id);

    f
}

#[test]
fn wheel_over_the_sticky_strip_requests_a_redraw() {
    let mut f = set_up();

    let strip = f
        .niri()
        .layout
        .active_monitor_ref()
        .unwrap()
        .sticky_strip_rect()
        .expect("the sticky strip must be shown");
    let pos: Point<f64, Logical> = strip.loc + strip.size.to_point().downscale(2.);
    f.niri_state().move_cursor(pos);

    // Settle the setup: the overview leaves a hotkey overlay open whose hiding would queue a
    // redraw of its own. Then start from an idle state.
    f.niri().hotkey_overlay.hide();
    while f.niri().advance_animations() {}
    let output = f.niri_output(1);
    f.niri().output_state.get_mut(&output).unwrap().redraw_state = RedrawState::Idle;

    // Feed the event synchronously so the redraw state is observed before the event loop gets a
    // chance to process the queued redraw.
    f.niri_state()
        .process_input_event(InputEvent::<TestInputBackend>::PointerAxis {
            event: TestPointerAxisEvent {
                time: InputTime::from_micros(0),
                source: AxisSource::Wheel,
                amount: Some(15.),
                amount_v120: Some(120.),
            },
        });

    let state = &f.niri().output_state.get(&output).unwrap().redraw_state;
    assert!(
        matches!(state, RedrawState::Queued),
        "scrolling the strip must request a redraw, got {state:?}"
    );
}
