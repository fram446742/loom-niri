use std::time::{Duration, Instant};

use niri_config::Config;
use niri_ipc::agent::{AgentAction, AgentButton};
use smithay::backend::input::{ButtonState, InputTime};
use smithay::input::pointer::{ButtonEvent, Focus, GrabStartData, MotionEvent};
use smithay::reexports::wayland_protocols::xdg::shell::client::xdg_toplevel::XdgToplevel;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::utils::{Point, SERIAL_COUNTER};
use smithay::wayland::shell::xdg::ToplevelSurface;

use super::client::ClientId;
use super::*;
use crate::input::AnyStartData;
use crate::input::move_grab::MoveGrab;
use crate::layout::LayoutElement as _;

/// Maps a window of an agent app and returns its client surface.
fn map_agent_window(
    f: &mut Fixture,
    id: ClientId,
) -> wayland_client::protocol::wl_surface::WlSurface {
    map_window(f, id, None, "")
}

/// Maps a window with an optional parent dialog, returning the client surface.
fn map_window(
    f: &mut Fixture,
    id: ClientId,
    parent: Option<&XdgToplevel>,
    title: &str,
) -> wayland_client::protocol::wl_surface::WlSurface {
    let surface = {
        let window = f.client(id).create_window();
        if let Some(parent) = parent {
            window.xdg_toplevel.set_parent(Some(parent));
        }
        window.xdg_toplevel.set_title(String::from(title));
        let surface = window.surface.clone();
        window.commit();
        surface
    };
    f.roundtrip(id);

    let window = f.client(id).window(&surface);
    window.attach_new_buffer();
    window.set_size(100, 100);
    window.ack_last_and_commit();
    f.double_roundtrip(id);

    surface
}

/// The compositor-side toplevel surface of the last mapped window.
fn server_surface(f: &mut Fixture) -> WlSurface {
    let mapped = f.niri().layout.windows().last().unwrap().1;
    mapped.toplevel().wl_surface().clone()
}

/// The compositor-side toplevel surface of the window with this title.
fn titled_toplevel(f: &mut Fixture, title: &str) -> ToplevelSurface {
    let mapped = f
        .niri()
        .layout
        .windows()
        .find(|(_, mapped)| mapped.title().as_deref() == Some(title))
        .unwrap()
        .1;
    mapped.toplevel().clone()
}

fn last_window_id(f: &mut Fixture) -> u64 {
    f.niri().layout.windows().last().unwrap().1.id().get()
}

#[test]
fn refuses_agent_input_until_user_focus_leaves() {
    let mut f = Fixture::new();
    f.add_output(1, (1920, 1080));

    let id = f.add_agent_client();
    map_agent_window(&mut f, id);
    let surface = server_surface(&mut f);
    let window_id = last_window_id(&mut f);

    f.niri_state().agent_start_takeover(surface.clone());

    let err = f.niri_state().agent_check_takeover().unwrap_err();
    assert!(err.contains("the user took over"), "{err}");
    assert!(err.contains(&window_id.to_string()), "{err}");

    // The IPC action path refuses too, instead of reaching the client.
    let (tx, rx) = async_channel::bounded(1);
    f.niri_state().agent_action(
        AgentAction::Key {
            id: window_id,
            keys: String::from("a"),
        },
        tx,
    );
    let reply = rx.try_recv().unwrap();
    assert!(
        matches!(&reply, Err(err) if err.contains("the user took over")),
        "{reply:?}"
    );

    // Focus leaving the app hands it back.
    f.niri_state().agent_on_user_focus(None);
    assert!(f.niri_state().agent_check_takeover().is_ok());
}

#[test]
fn keeps_takeover_on_another_window_of_the_same_app() {
    let mut f = Fixture::new();
    f.add_output(1, (1920, 1080));

    let id = f.add_agent_client();
    map_agent_window(&mut f, id);
    let first = server_surface(&mut f);
    f.niri_state().agent_start_takeover(first.clone());

    map_agent_window(&mut f, id);
    let second = server_surface(&mut f);
    assert_ne!(first, second);

    // The app is operated, so its dialogs may take the focus.
    assert!(f.niri_state().agent_user_operates(&second));

    // Following the focus to the dialog keeps the takeover and moves it along.
    f.niri_state().agent_on_user_focus(Some(&second));
    let err = f.niri_state().agent_check_takeover().unwrap_err();
    assert!(err.contains("the user took over"), "{err}");

    // Any focus outside the app ends it.
    f.niri_state().agent_on_user_focus(None);
    assert!(f.niri_state().agent_check_takeover().is_ok());
    assert!(!f.niri_state().agent_user_operates(&second));
}

#[test]
fn ends_takeover_when_the_window_is_destroyed() {
    let mut f = Fixture::new();
    f.add_output(1, (1920, 1080));

    let id = f.add_agent_client();
    let client_surface = map_agent_window(&mut f, id);
    let surface = server_surface(&mut f);
    f.niri_state().agent_start_takeover(surface);
    assert!(f.niri_state().agent_check_takeover().is_err());

    {
        let window = f.client(id).window(&client_surface);
        window.xdg_toplevel.destroy();
        window.surface.destroy();
    }
    f.double_roundtrip(id);

    assert!(f.niri_state().agent_check_takeover().is_ok());
}

#[test]
fn delayed_click_is_refused_after_takeover_starts() {
    let mut f = Fixture::new();
    f.add_output(1, (1920, 1080));

    let id = f.add_agent_client();
    map_agent_window(&mut f, id);
    // The client must handle the pointer for the click to be addressed to it.
    f.client(id).bind_pointer();
    f.double_roundtrip(id);

    let surface = server_surface(&mut f);
    let window_id = last_window_id(&mut f);

    // The click is delayed after the pointer enters and the keyboard focus arrives; the user
    // takes the window over before the timer fires.
    let (tx, rx) = async_channel::bounded(1);
    f.niri_state().agent_action(
        AgentAction::Click {
            id: window_id,
            x: 10.,
            y: 10.,
            button: AgentButton::Left,
            count: 1,
        },
        tx,
    );
    f.niri_state().agent_start_takeover(surface);

    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        f.dispatch_server(Duration::from_millis(20));
        if let Ok(reply) = rx.try_recv() {
            assert!(
                matches!(&reply, Err(err) if err.contains("the user took over")),
                "{reply:?}"
            );
            return;
        }
        assert!(Instant::now() < deadline, "no reply from the delayed click");
    }
}

#[test]
fn replays_held_modifiers_on_takeover() {
    let mut f = Fixture::new();
    f.add_output(1, (1920, 1080));

    let id = f.add_agent_client();
    map_agent_window(&mut f, id);
    let surface = server_surface(&mut f);

    // The user holds Ctrl before clicking the agent window.
    {
        let keyboard = f.niri_state().niri.seat.get_keyboard().unwrap();
        let mut mods = keyboard.modifier_state();
        mods.ctrl = true;
        keyboard.set_modifier_state(mods);
    }

    f.niri_state().agent_start_takeover(surface);

    let keyboard = f.niri_state().agent_seat().get_keyboard().unwrap();
    assert!(keyboard.modifier_state().ctrl);
}

#[test]
fn compositor_pointer_grab_skips_takeover_and_forwarding() {
    let mut f = Fixture::new();
    f.add_output(1, (1920, 1080));

    let id = f.add_agent_client();
    map_agent_window(&mut f, id);
    f.client(id).bind_pointer();
    f.double_roundtrip(id);
    let surface = server_surface(&mut f);
    f.niri_state().niri.pointer_contents.surface = Some((surface.clone(), Point::from((10., 10.))));

    // A compositor grab (Mod+LMB move) owns the pointer.
    {
        let state = f.niri_state();
        let window = state.niri.layout.windows().last().unwrap().1.window.clone();
        let start = AnyStartData::Pointer(GrabStartData {
            focus: None,
            button: 0x110,
            location: Point::from((10., 10.)),
        });
        let grab = MoveGrab::new(state, start, window, false, None).unwrap();
        let pointer = state.niri.seat.get_pointer().unwrap();
        pointer.set_grab(state, grab, SERIAL_COUNTER.next_serial(), Focus::Clear);
    }
    assert!(f.niri_state().niri.seat.get_pointer().unwrap().is_grabbed());

    // A press under the grab does not take the window over.
    f.niri_state()
        .agent_user_button(0x110, ButtonState::Pressed, InputTime::now());
    assert!(f.niri_state().agent_check_takeover().is_ok());

    // Nor is the user's motion passed to the agent pointer.
    f.niri_state().agent_start_takeover(surface.clone());
    assert!(!f.niri_state().agent_user_drives_pointer());
    f.niri_state().agent_user_motion(
        Some((surface, Point::from((10., 10.)))),
        Point::from((10., 10.)),
        InputTime::now(),
    );
    assert!(!f.niri_state().agent_user_drives_pointer());
}

#[test]
fn agent_off_is_a_clean_error() {
    let mut config = Config::default();
    config.agent.off = true;
    let mut f = Fixture::with_config(config);

    let err = f.niri_state().agent_check_takeover().unwrap_err();
    assert!(err.contains("agent seat is off"), "{err}");
}

#[test]
fn only_dialogs_of_the_operated_window_may_take_focus() {
    let mut f = Fixture::new();
    f.add_output(1, (1920, 1080));

    let id = f.add_agent_client();
    let client_surface = map_window(&mut f, id, None, "main");
    let taken_over = titled_toplevel(&mut f, "main");
    f.niri_state()
        .agent_start_takeover(taken_over.wl_surface().clone());

    let parent = f.client(id).window(&client_surface).xdg_toplevel.clone();

    // A window of the same client that is not this window's dialog must not take the focus.
    map_window(&mut f, id, None, "plain");
    let plain = titled_toplevel(&mut f, "plain");
    f.niri_state()
        .agent_start_takeover(taken_over.wl_surface().clone());
    assert!(f.niri_state().agent_opened(&plain));

    // A window parented to the operated window is its dialog and may take the focus.
    map_window(&mut f, id, Some(&parent), "dialog");
    let dialog = titled_toplevel(&mut f, "dialog");
    f.niri_state()
        .agent_start_takeover(taken_over.wl_surface().clone());
    assert!(!f.niri_state().agent_opened(&dialog));
}

/// Puts the user's pointer on the agent window and returns its server-side surface.
fn point_user_pointer_at(f: &mut Fixture, surface: &WlSurface) -> WlSurface {
    f.niri_state().niri.pointer_contents.surface = Some((surface.clone(), Point::from((10., 10.))));
    let pointer = f.niri_state().niri.seat.get_pointer().unwrap();
    pointer.motion(
        f.niri_state(),
        Some((surface.clone(), Point::from((0., 0.)))),
        &MotionEvent {
            location: Point::from((10., 10.)),
            serial: SERIAL_COUNTER.next_serial(),
            time: InputTime::now(),
        },
    );
    pointer.frame(f.niri_state());
    surface.clone()
}

#[test]
fn mouse_press_and_drag_reach_agent_takeover() {
    let mut f = Fixture::new();
    f.add_output(1, (1920, 1080));

    let id = f.add_agent_client();
    map_agent_window(&mut f, id);
    f.client(id).bind_pointer();
    f.double_roundtrip(id);
    let surface = server_surface(&mut f);
    let surface = point_user_pointer_at(&mut f, &surface);

    // on_pointer_button() presses before it forwards to the agent seat; Smithay then installs
    // its implicit click grab, which must not hide the press from takeover.
    let pointer = f.niri_state().niri.seat.get_pointer().unwrap();
    pointer.button(
        f.niri_state(),
        &ButtonEvent {
            serial: SERIAL_COUNTER.next_serial(),
            time: InputTime::now(),
            button: 0x110,
            state: ButtonState::Pressed,
        },
    );
    pointer.frame(f.niri_state());
    assert!(
        pointer.is_grabbed(),
        "a plain press installs the implicit click grab"
    );

    f.niri_state()
        .agent_user_button(0x110, ButtonState::Pressed, InputTime::now());
    assert!(
        f.niri_state().agent_check_takeover().is_err(),
        "a press on an agent window must take it over"
    );

    // Dragging with the button held still drives the agent pointer.
    let location = Point::from((12., 12.));
    let event = MotionEvent {
        location,
        serial: SERIAL_COUNTER.next_serial(),
        time: InputTime::now(),
    };
    pointer.motion(
        f.niri_state(),
        Some((surface.clone(), Point::from((0., 0.)))),
        &event,
    );
    pointer.frame(f.niri_state());
    f.niri_state().agent_user_motion(
        Some((surface, Point::from((0., 0.)))),
        location,
        InputTime::now(),
    );
    assert!(
        f.niri_state().agent_user_drives_pointer(),
        "dragging on a taken-over window must drive the agent pointer"
    );
}

#[test]
fn delayed_click_replies_when_the_window_closed_first() {
    let mut f = Fixture::new();
    f.add_output(1, (1920, 1080));

    let id = f.add_agent_client();
    let client_surface = map_agent_window(&mut f, id);
    f.client(id).bind_pointer();
    f.double_roundtrip(id);
    let window_id = last_window_id(&mut f);

    // The click is delayed after the pointer enters; close the window before it lands.
    let (tx, rx) = async_channel::bounded(1);
    f.niri_state().agent_action(
        AgentAction::Click {
            id: window_id,
            x: 10.,
            y: 10.,
            button: AgentButton::Left,
            count: 1,
        },
        tx,
    );
    {
        let window = f.client(id).window(&client_surface);
        window.xdg_toplevel.destroy();
        window.surface.destroy();
    }
    f.double_roundtrip(id);

    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        f.dispatch_server(Duration::from_millis(20));
        if let Ok(reply) = rx.try_recv() {
            assert!(
                matches!(&reply, Err(err) if err.contains("closed")),
                "{reply:?}"
            );
            return;
        }
        assert!(Instant::now() < deadline, "no reply from the delayed click");
    }
}
