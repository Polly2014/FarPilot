#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
mod windows;

fn main() -> anyhow::Result<()> {
    let mut arguments = std::env::args().skip(1);
    match (
        arguments.next().as_deref(),
        arguments.next().as_deref(),
        arguments.next(),
    ) {
        (Some("--version"), None, None) => {
            println!("farpilot-host-runner {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        (Some("run"), None, None) => run(false),
        (Some("run"), Some("--native"), None) => run(true),
        _ => anyhow::bail!("usage: farpilot-host-runner [--version|run [--native]]"),
    }
}

#[cfg(windows)]
fn run(native: bool) -> anyhow::Result<()> {
    windows::run(native)
}

#[cfg(not(windows))]
fn run(_native: bool) -> anyhow::Result<()> {
    anyhow::bail!("FarPilot Host runner requires native Windows")
}
