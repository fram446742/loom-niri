use fixture::Fixture;

mod client;
pub(crate) mod fixture;
mod gpu;
mod server;
mod shader_runtime;
mod shaders;
mod test_input_backend;

mod animations;
mod binds;
#[cfg(feature = "navigation")]
mod carousel;
mod color_management;
mod commit_timing;
mod confine_mouse;
mod floating;
mod fullscreen;
#[cfg(feature = "navigation")]
mod grid_actions;
#[cfg(feature = "navigation")]
mod grid_activation;
#[cfg(feature = "navigation")]
mod grid_flow;
#[cfg(feature = "navigation")]
mod grid_focus_follows_mouse;
#[cfg(feature = "navigation")]
mod grid_input;
#[cfg(feature = "navigation")]
mod grid_scroll;

mod keyboard_config;
mod layer_shell;
mod pick_color;
mod pointer_warping;
mod remove_output;
mod renderer_cleanup;
mod sticky_input;
mod suspended;
#[cfg(feature = "agent")]
mod takeover;
mod transactions;
mod virtual_output;
mod virtual_pointer;
mod window_opening;
mod xdg_decoration;
