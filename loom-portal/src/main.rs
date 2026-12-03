use std::future::pending;

fn usage() -> &'static str {
    "loom-portal [--help | --version]\n\n\
     Runs the xdg-desktop-portal backend on org.freedesktop.impl.portal.desktop.loom.\n"
}

fn main() -> anyhow::Result<()> {
    if std::env::args().any(|arg| arg == "--help" || arg == "-h") {
        print!("{}", usage());
        return Ok(());
    }
    if std::env::args().any(|arg| arg == "--version" || arg == "-V") {
        println!("{} {}", env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    async_io::block_on(run())
}

async fn run() -> anyhow::Result<()> {
    let _connection = loom_portal::serve().await?;
    pending::<()>().await;
    Ok(())
}
