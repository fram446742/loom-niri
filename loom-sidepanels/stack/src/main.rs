use anyhow::Result;
use clap::{Parser, Subcommand};
use fslock::LockFile;
use loom_sidepanels_stack::commands::Target;
use loom_sidepanels_stack::config::{Side, load_config};
use loom_sidepanels_stack::niri::{connect, connect_waiting};
use loom_sidepanels_stack::state::{get_default_cache_dir, load_state};
use loom_sidepanels_stack::{AppState, Ctx, Direction, commands, config};

#[derive(Parser)]
#[command(name = "loom-sidepanels-stack")]
#[command(about = "A dual floating sidepanel manager for Niri")]
#[command(version)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Toggle the focused window in/out of the given panel.
    ToggleWindow {
        #[arg(value_enum)]
        side: Side,
    },
    /// Send the focused window to a specific destination (left, right,
    /// center, or floating). `center` removes from whichever panel is
    /// tracking the window and un-floats it, returning it to the normal
    /// niri tape. `floating` removes from panel tracking but leaves the
    /// window floating exactly where it is. Unlike `toggle-window`, `send`
    /// is not toggling: a window already on `target` stays there.
    Send {
        #[arg(value_enum)]
        target: Target,
    },
    /// Hide or show the given panel.
    ToggleVisibility {
        #[arg(value_enum)]
        side: Side,
    },
    /// Reverse the order of windows in the given panel's stack.
    Flip {
        #[arg(value_enum)]
        side: Side,
    },
    /// Force re-stacking of windows on both panels.
    Reorder,
    /// Close the focused window. Removes it from whichever panel tracks it.
    Close,
    /// Focus-cycle through the windows in the given panel.
    Focus {
        #[arg(value_enum)]
        side: Side,
        #[arg(value_enum, default_value_t = Direction::Next)]
        direction: Direction,
    },
    /// Move a given panel's tracked windows from workspace N to the current one.
    MoveFrom {
        #[arg(value_enum)]
        side: Side,
        workspace: u64,
    },
    /// Generate a default config file if none exists.
    Init,
    /// Run a daemon to listen for window events.
    Listen,
}

fn main() -> Result<()> {
    let cli = Cli::parse();

    if let Commands::Init = cli.command {
        return config::init_config();
    }

    // Install the signal mask before migration/config/connect so SIGHUP can
    // never terminate the daemon during startup; `listen` calls it again
    // (idempotent).
    if matches!(&cli.command, Commands::Listen) {
        commands::install_signal_handlers()?;
    }

    let cache_dir = get_default_cache_dir()?;
    let mut lock_path = cache_dir.clone();
    lock_path.push("instance.lock");
    let mut lock_file = LockFile::open(&lock_path)?;

    if !matches!(cli.command, Commands::Listen) && !lock_file.try_lock()? {
        lock_file.lock()?;
    }
    let config = load_config();
    let state = if matches!(cli.command, Commands::Listen) {
        AppState::default()
    } else {
        load_state(&cache_dir)?
    };
    // The listener waits for niri (a compositor restart must not end panel
    // management); one-shot commands fail fast instead.
    let mut socket = if matches!(cli.command, Commands::Listen) {
        connect_waiting()
    } else {
        connect()?
    };

    // One-shot cleanup of struts older releases wrote into niri's config.
    // Errors are reported, never fatal: the spacers replace them either way.
    if let Err(err) =
        loom_sidepanels_stack::struts::migrate_legacy_struts(&config, &cache_dir, &mut socket)
    {
        eprintln!("loom-sidepanels-stack: legacy strut migration failed: {err:#}");
    }

    if !config.enabled && !matches!(&cli.command, Commands::Listen | Commands::Init) {
        anyhow::bail!(
            "loom-sidepanels-stack is disabled (`enabled = false` in config.toml); \
             set `enabled = true` to manage panels again"
        );
    }

    let mut ctx = Ctx {
        state,
        config,
        socket,
        cache_dir,
    };

    match cli.command {
        Commands::ToggleWindow { side } => commands::toggle_window(&mut ctx, side)?,
        Commands::Send { target } => commands::send(&mut ctx, target)?,
        Commands::ToggleVisibility { side } => commands::toggle_visibility(&mut ctx, side)?,
        Commands::Flip { side } => commands::toggle_flip(&mut ctx, side)?,
        Commands::Reorder => commands::reorder(&mut ctx)?,
        Commands::Close => commands::close(&mut ctx)?,
        Commands::Focus { side, direction } => commands::focus(&mut ctx, side, direction)?,
        Commands::MoveFrom { side, workspace } => commands::move_from(&mut ctx, side, workspace)?,
        Commands::Init => unreachable!(),
        Commands::Listen => commands::listen(ctx)?,
    }

    Ok(())
}
