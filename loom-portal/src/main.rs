use std::future::pending;

fn usage() -> &'static str {
    "loom-portal [--help|-h | --version|-V]\n\n\
     Without arguments, runs the xdg-desktop-portal backend on\n\
     org.freedesktop.impl.portal.desktop.loom.\n"
}

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.as_slice() {
        [] => {}
        [arg] if arg == "--help" || arg == "-h" => {
            print!("{}", usage());
            return Ok(());
        }
        [arg] if arg == "--version" || arg == "-V" => {
            println!("{} {}", env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        _ => {
            eprintln!(
                "loom-portal: unexpected argument(s): {}\n\n{}",
                args.join(" "),
                usage()
            );
            std::process::exit(2);
        }
    }
    async_io::block_on(run())
}

async fn run() -> anyhow::Result<()> {
    let _connection = loom_portal::serve().await?;
    pending::<()>().await;
    Ok(())
}
