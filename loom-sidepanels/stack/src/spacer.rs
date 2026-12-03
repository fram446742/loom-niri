//! Transparent layer-shell spacers that reserve the panel edges.
//!
//! One 1x1 surface per output and managed side, anchored to that edge with an
//! exclusive zone equal to the desired reservation. The compositor tears the
//! zone down when the socket closes, so SIGTERM/SIGKILL can never leave a
//! stale gutter behind (unlike the KDL struts this replaces).
//!
//! Surfaces live on a dedicated Wayland thread so the blocking niri event
//! loop in `listen` can keep driving layout updates; values arrive over a
//! calloop channel.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

use anyhow::{Context as _, Result};
use calloop::EventLoop;
use calloop::channel::{Channel, Event as ChannelEvent, channel};
use calloop_wayland_source::WaylandSource;
use smithay_client_toolkit::compositor::{CompositorHandler, CompositorState, Region};
use smithay_client_toolkit::output::{OutputHandler, OutputState};
use smithay_client_toolkit::registry::{ProvidesRegistryState, RegistryState};
use smithay_client_toolkit::shell::WaylandSurface;
use smithay_client_toolkit::shell::wlr_layer::{
    Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface,
    LayerSurfaceConfigure,
};
use smithay_client_toolkit::shm::slot::{Buffer, SlotPool};
use smithay_client_toolkit::shm::{Shm, ShmHandler};
use smithay_client_toolkit::{delegate_registry, registry_handlers};
use wayland_client::globals::registry_queue_init;
use wayland_client::protocol::{wl_output, wl_shm, wl_surface};
use wayland_client::{Connection, QueueHandle};

use crate::config::{Config, Side};
use crate::struts::desired_struts;

static INSTANCE: OnceLock<SpacerHandle> = OnceLock::new();

/// A live spacer daemon, used by the `listen` process.
pub struct SpacerHandle {
    tx: calloop::channel::Sender<[i32; 2]>,
    /// Last visibility inputs, so a SIGHUP can recompute without waiting for
    /// the next niri event.
    last: Mutex<([usize; 2], [bool; 2])>,
    sent: Mutex<[i32; 2]>,
    /// Set after reporting that the spacer thread is gone, so the journal is
    /// not spammed on every reorder.
    failed: AtomicBool,
}

impl SpacerHandle {
    /// Publish the reservation implied by the current config and panel state.
    /// Returns whether the values changed (the working area then moves and
    /// floating-window baselines must be dropped).
    pub fn update(&self, config: &Config, visible: [usize; 2], hidden: [bool; 2]) -> bool {
        *self.last.lock().unwrap() = (visible, hidden);
        self.send(values(desired_struts(config, visible, hidden)))
    }

    /// Recompute from the config file, keeping the last known panel state.
    pub fn reload(&self) {
        let (visible, hidden) = *self.last.lock().unwrap();
        self.send(values(desired_struts(
            &crate::config::load_config(),
            visible,
            hidden,
        )));
    }

    fn send(&self, values: [i32; 2]) -> bool {
        let mut sent = self.sent.lock().unwrap();
        if *sent == values {
            return false;
        }
        // Latch only values the spacer thread actually received; otherwise the
        // daemon would keep believing a dead thread holds the reservation.
        match self.tx.send(values) {
            Ok(()) => {
                *sent = values;
                self.failed.store(false, Ordering::Relaxed);
                true
            }
            Err(_) => {
                if !self.failed.swap(true, Ordering::Relaxed) {
                    eprintln!(
                        "loom-sidepanels-stack: spacer thread is not running; \
                         panel space is not reserved"
                    );
                }
                false
            }
        }
    }
}

fn values(struts: Vec<(Side, i32)>) -> [i32; 2] {
    let mut values = [0; 2];
    for (side, value) in struts {
        values[side as usize] = value;
    }
    values
}

/// Starts the spacer thread once for this process. Failures never abort the
/// daemon: without a Wayland connection the panels simply stop reserving.
pub fn install() -> Result<()> {
    if INSTANCE.get().is_some() {
        return Ok(());
    }
    let (tx, channel) = channel::<[i32; 2]>();
    std::thread::Builder::new()
        .name("sidepanels-spacer".to_owned())
        .spawn(move || {
            if let Err(err) = run(channel) {
                eprintln!("loom-sidepanels-stack: spacer client stopped: {err:#}");
            }
        })
        .context("cannot spawn the spacer thread")?;
    let _ = INSTANCE.set(SpacerHandle {
        tx,
        last: Mutex::new(([0; 2], [false; 2])),
        sent: Mutex::new([0; 2]),
        failed: AtomicBool::new(false),
    });
    Ok(())
}

/// Recompute the reservation from the config file after SIGHUP.
pub fn reload() {
    if let Some(handle) = INSTANCE.get() {
        handle.reload();
    }
}

/// Publish the reservation for the given panel state. No-op when this
/// process does not own the spacers (one-shot CLI commands); returns whether
/// the values changed.
pub fn update(config: &Config, visible: [usize; 2], hidden: [bool; 2]) -> bool {
    INSTANCE
        .get()
        .is_some_and(|handle| handle.update(config, visible, hidden))
}

/// True when this process owns the spacer surfaces.
pub fn installed() -> bool {
    INSTANCE.get().is_some()
}

fn anchor_for(side: Side) -> Anchor {
    match side {
        Side::Left => Anchor::LEFT,
        Side::Right => Anchor::RIGHT,
    }
}

fn zone_for(value: i32) -> Option<i32> {
    (value > 0).then_some(value)
}

struct State {
    registry: RegistryState,
    compositor: CompositorState,
    layer_shell: LayerShell,
    shm: Shm,
    outputs: OutputState,
    values: [i32; 2],
    spacers: Vec<Spacer>,
}

struct Spacer {
    output: wl_output::WlOutput,
    side: Side,
    layer: LayerSurface,
    pool: SlotPool,
    buffer: Option<Buffer>,
}

fn run(channel: Channel<[i32; 2]>) -> Result<()> {
    let conn = Connection::connect_to_env().context("cannot connect to Wayland")?;
    let (globals, queue) = registry_queue_init::<State>(&conn)?;
    let qh = queue.handle();
    let mut state = State {
        registry: RegistryState::new(&globals),
        compositor: CompositorState::bind(&globals, &qh)?,
        layer_shell: LayerShell::bind(&globals, &qh)?,
        shm: Shm::bind(&globals, &qh)?,
        outputs: OutputState::new(&globals, &qh),
        values: [0; 2],
        spacers: Vec::new(),
    };
    let mut queue = queue;
    queue.roundtrip(&mut state)?;

    let mut event_loop: EventLoop<State> = EventLoop::try_new()?;
    let handle = event_loop.handle();
    handle
        .insert_source(channel, move |event, _, state: &mut State| {
            if let ChannelEvent::Msg(values) = event {
                state.apply(&qh, values);
            }
        })
        .map_err(|err| anyhow::anyhow!("calloop channel: {err}"))?;
    WaylandSource::new(conn, queue)
        .insert(handle)
        .map_err(|err| anyhow::anyhow!("calloop wayland source: {err}"))?;

    event_loop
        .run(None, &mut state, |_| {})
        .map_err(|err| anyhow::anyhow!("spacer event loop: {err}"))?;
    Ok(())
}

impl State {
    fn apply(&mut self, qh: &QueueHandle<Self>, values: [i32; 2]) {
        self.values = values;
        // Release sides that no longer reserve, then create or retune the
        // rest. Dropping a LayerSurface destroys its group and zone.
        self.spacers.retain(|spacer| {
            values[spacer.side as usize] > 0 && self.outputs.info(&spacer.output).is_some()
        });
        let outputs: Vec<wl_output::WlOutput> = self.outputs.outputs().collect();
        for output in outputs {
            for side in Side::ALL {
                let Some(zone) = zone_for(values[side as usize]) else {
                    continue;
                };
                match self
                    .spacers
                    .iter_mut()
                    .find(|spacer| spacer.output == output && spacer.side == side)
                {
                    Some(spacer) => spacer.set_zone(zone),
                    None => {
                        if let Err(err) = self.create(qh, output.clone(), side, zone) {
                            eprintln!("loom-sidepanels-stack: cannot create spacer: {err}");
                        }
                    }
                }
            }
        }
    }

    fn create(
        &mut self,
        qh: &QueueHandle<Self>,
        output: wl_output::WlOutput,
        side: Side,
        zone: i32,
    ) -> Result<()> {
        let surface = self.compositor.create_surface(qh);
        let layer = self.layer_shell.create_layer_surface(
            qh,
            surface,
            Layer::Bottom,
            Some("loom-sidepanels-stack"),
            Some(&output),
        );
        layer.set_anchor(anchor_for(side));
        layer.set_size(1, 1);
        layer.set_exclusive_zone(zone);
        layer.set_keyboard_interactivity(KeyboardInteractivity::None);
        // An empty input region keeps the 1x1 surface from swallowing clicks
        // on the screen edge.
        let region = Region::new(&self.compositor)?;
        layer.set_input_region(Some(region.wl_region()));
        layer.commit();

        let pool = SlotPool::new(4096, &self.shm).context("cannot create spacer shm pool")?;
        self.spacers.push(Spacer {
            output,
            side,
            layer,
            pool,
            buffer: None,
        });
        Ok(())
    }
}

impl Spacer {
    fn set_zone(&mut self, zone: i32) {
        self.layer.set_exclusive_zone(zone);
        self.layer.commit();
    }

    fn ensure_buffer(&mut self) {
        if self.buffer.is_some() {
            return;
        }
        let Ok((buffer, canvas)) = self.pool.create_buffer(1, 1, 4, wl_shm::Format::Argb8888)
        else {
            return;
        };
        canvas.fill(0);
        if buffer.attach_to(self.layer.wl_surface()).is_err() {
            return;
        }
        self.layer.commit();
        self.buffer = Some(buffer);
    }
}

impl CompositorHandler for State {
    fn scale_factor_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: i32,
    ) {
    }
    fn transform_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: wl_output::Transform,
    ) {
    }
    fn frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: u32) {}
    fn surface_enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }
    fn surface_leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }
}

impl OutputHandler for State {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.outputs
    }
    fn new_output(&mut self, _: &Connection, qh: &QueueHandle<Self>, _: wl_output::WlOutput) {
        // A monitor plugged in after startup must get its spacers without
        // waiting for an unrelated reorder event.
        self.apply(qh, self.values);
    }
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn output_destroyed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        output: wl_output::WlOutput,
    ) {
        self.spacers.retain(|spacer| spacer.output != output);
    }
}

impl LayerShellHandler for State {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, layer: &LayerSurface) {
        self.spacers.retain(|spacer| spacer.layer != *layer);
    }
    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        layer: &LayerSurface,
        _: LayerSurfaceConfigure,
        _: u32,
    ) {
        if let Some(spacer) = self
            .spacers
            .iter_mut()
            .find(|spacer| spacer.layer == *layer)
        {
            spacer.ensure_buffer();
        }
    }
}

impl ShmHandler for State {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

impl ProvidesRegistryState for State {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }
    registry_handlers![OutputState];
}

delegate_registry!(State);
smithay_client_toolkit::delegate_dispatch2!(State);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spacers_anchor_to_their_reserved_edge() {
        assert_eq!(anchor_for(Side::Left), Anchor::LEFT);
        assert_eq!(anchor_for(Side::Right), Anchor::RIGHT);
    }

    #[test]
    fn zero_or_negative_reservation_creates_no_surface() {
        assert_eq!(zone_for(410), Some(410));
        assert_eq!(zone_for(1), Some(1));
        assert_eq!(zone_for(0), None);
        assert_eq!(zone_for(-20), None);
    }

    #[test]
    fn values_are_indexed_by_side() {
        assert_eq!(
            values(vec![(Side::Left, 30), (Side::Right, 410)]),
            [30, 410]
        );
        assert_eq!(values(vec![]), [0, 0]);
    }

    #[test]
    fn handle_update_reports_changes_and_ignores_missing_install() {
        // The thread is not started in tests; only the shared last-state
        // latch is exercised through a detached handle.
        let (tx, _channel) = channel::<[i32; 2]>();
        let handle = SpacerHandle {
            tx,
            last: Mutex::new(([0; 2], [false; 2])),
            sent: Mutex::new([0; 2]),
            failed: AtomicBool::new(false),
        };
        let mut config = Config::default();
        config.right = crate::config::Panel {
            enabled: true,
            strut: Some(10),
            ..crate::config::Panel::default()
        };
        assert!(handle.update(&config, [0, 1], [false, false]));
        assert_eq!(*handle.last.lock().unwrap(), ([0, 1], [false, false]));
        assert!(!handle.update(&config, [0, 1], [false, false]));
        assert!(!installed());
    }

    #[test]
    fn a_dead_spacer_thread_does_not_latch_unapplied_values() {
        // Given: a handle whose receiver thread has already exited.
        let (tx, channel) = channel::<[i32; 2]>();
        drop(channel);
        let handle = SpacerHandle {
            tx,
            last: Mutex::new(([0; 2], [false; 2])),
            sent: Mutex::new([0; 2]),
            failed: AtomicBool::new(false),
        };

        // When: new values are published.
        assert!(!handle.send([20, 0]));

        // Then: the sent latch still reflects what the compositor has, so a
        // later successful send retries instead of being suppressed.
        assert_eq!(*handle.sent.lock().unwrap(), [0, 0]);
        assert!(handle.failed.load(Ordering::Relaxed));
    }
}
