use smithay::utils::Point;
use wayland_client::protocol::wl_pointer;

use super::*;

const BTN_LEFT: u32 = 0x110;

// The picker grab runs with the pointer locked, and rendering with the magnifier on locks the
// pointer too: capturing from inside the grab deadlocked niri.
#[cfg(feature = "navigation")]
#[test]
fn pick_color_with_magnifier() {
    let mut f = Fixture::new();
    f.add_output(1, (1920, 1080));
    f.niri_state().backend.headless().add_renderer().unwrap();
    let id = f.add_client();

    f.niri().toggle_magnifier();
    f.niri_complete_animations();
    assert!(f.niri().magnifier_active);

    let (tx, rx) = async_channel::bounded(1);
    f.niri_state().handle_pick_color(tx, false);
    assert!(f.niri().pick_color_ui.is_open());
    // The headless renderer doesn't take the pointer lock the magnifier deadlocked on, so the
    // deadlock itself can't reproduce here. The invariant that avoids it can: the grab asks for
    // the capture instead of doing it inside the pointer lock.
    assert!(
        f.niri().pick_color_ui.take_rendered(),
        "opening the picker did not defer the capture"
    );

    let pointer = f.client(id).state.virtual_pointer();
    pointer.motion(0, 10., 10.);
    pointer.frame();
    f.roundtrip(id);
    pointer.axis_discrete(0, wl_pointer::Axis::VerticalScroll, 15., 1);
    pointer.frame();
    f.roundtrip(id);

    pointer.button(0, BTN_LEFT, wl_pointer::ButtonState::Pressed);
    pointer.frame();
    f.roundtrip(id);
    assert!(rx.try_recv().unwrap().is_some());
    assert!(!f.niri().pick_color_ui.is_open());
    // The grab waits for the release, so that it doesn't reach clients.
    assert!(f.niri().seat.get_pointer().unwrap().is_grabbed());

    pointer.button(0, BTN_LEFT, wl_pointer::ButtonState::Released);
    pointer.frame();
    f.roundtrip(id);
    assert!(!f.niri().seat.get_pointer().unwrap().is_grabbed());
}

// Opening the picker from a click that is still held must not steal the client's pointer: it
// gets the release, then the picker takes focus like the previous test.
#[test]
fn pick_color_keeps_initiating_button_focus() {
    let mut f = Fixture::new();
    f.add_output(1, (1920, 1080));
    f.niri_state().backend.headless().add_renderer().unwrap();
    let id = f.add_client();

    let window = f.client(id).create_window();
    let surface = window.surface.clone();
    window.commit();
    f.roundtrip(id);
    let window = f.client(id).window(&surface);
    window.attach_new_buffer();
    window.set_size(100, 100);
    window.ack_last_and_commit();
    f.double_roundtrip(id);
    f.niri_complete_animations();
    let output = f.niri_output(1);
    f.niri().update_render_elements(Some(&output));

    let pointer_handle = f.niri().seat.get_pointer().unwrap().clone();
    f.niri_state().move_cursor(Point::from((50., 50.)));
    f.roundtrip(id);
    assert!(pointer_handle.current_focus().is_some());

    let pointer = f.client(id).state.virtual_pointer();
    // The click that launches the picker, e.g. on a bar button.
    pointer.button(0, BTN_LEFT, wl_pointer::ButtonState::Pressed);
    pointer.frame();
    f.roundtrip(id);

    let (tx, rx) = async_channel::bounded(1);
    f.niri_state().handle_pick_color(tx, false);
    assert!(f.niri().pick_color_ui.is_open());
    // The held button keeps the pointer on its client, like an implicit grab.
    assert!(pointer_handle.current_focus().is_some());

    pointer.button(0, BTN_LEFT, wl_pointer::ButtonState::Released);
    pointer.frame();
    f.roundtrip(id);
    // The release was delivered, so the picker took the pointer focus.
    assert!(pointer_handle.current_focus().is_none());
    assert!(f.niri().pick_color_ui.is_open());
    assert!(rx.try_recv().is_err());

    pointer.button(0, BTN_LEFT, wl_pointer::ButtonState::Pressed);
    pointer.frame();
    f.roundtrip(id);
    assert!(rx.try_recv().unwrap().is_some());
    assert!(!f.niri().pick_color_ui.is_open());
    assert!(pointer_handle.is_grabbed());

    pointer.button(0, BTN_LEFT, wl_pointer::ButtonState::Released);
    pointer.frame();
    f.roundtrip(id);
    assert!(!pointer_handle.is_grabbed());
}
