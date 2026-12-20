//! Dedicated non-PTY forced command for the Herdr 0.9.5 default Machine profile.
use std::io::{IsTerminal, Read};
use std::path::Path;
use std::time::Duration;

use anyhow::{Result, bail, ensure};
use farpilot_core::frame::{NATIVE_HERDR_PROTOCOL, NATIVE_HERDR_VERSION};
use serde_json::json;
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;
use tokio::net::UnixStream;
use tokio::sync::mpsc;
use tokio::time::timeout;

use crate::local_attach::{LocalAttachFrame, read_frame, write_frame};

const BINARY: &str = "/usr/local/bin/herdr";
const READY: &[u8] = b"\nherdr-remote-output-ready:1\n";
const MAX_REQUEST: usize = 4096;

#[derive(Clone, Copy)]
enum Operation {
    Platform,
    Locate,
    Client,
    Server,
    Bridge,
}

// Match the complete upstream request, including its transport and quoting.
// Neither scripts nor arguments from SSH ever reach a command interpreter.
fn classify(script: bool, bytes: &[u8]) -> Result<Operation> {
    let digest = format!("{:x}", Sha256::digest(bytes));
    Ok(match (script, digest.as_str()) {
        (true, "d2f0f30a0ae6ae78536d9b24d6cc44459b72653ac62a7a7cf62ca33f822a4e5d") => {
            Operation::Platform
        }
        (false, "aca79b8e6983be9294d62a87315ee128501ad44f7a9c999092739006158ab1a0")
        // The Linux candidate list differs from macOS (Linuxbrew vs Homebrew).
        | (true, "5f3fe468c50500a8f1499de2e199ebf0202f3f7ed2e361e1ae0a8fc37a21b1ef")
        | (true, "357c7d6b95217175f725d2a8f73dfb1feed3a2e89c8ae3d078875620440fdf91") => {
            Operation::Locate
        }
        (true, "c9afdf23bfb3cf114e50849e8bff0f1180ea2dcba50a50b2b33769093377c4e1") => {
            Operation::Client
        }
        (true, "b369a371a25485bd589561c647e5920baae34729b0e1f828b49bc62b9b5bc0e1") => {
            Operation::Server
        }
        (false, "d31705eb0e0a726fa2ac22493137708fe15c0a3ac4c7e04e4bcd58c99ff3b5a6")
        | (false, "4dc15eb724ded4c722503a3da947848809f829116b29cf5447b13b797b03b652")
        | (true, "5d028fe072845bd7caaf89215e0cde2658d1d629ad1eeb87ad7165f68b19503a") => {
            Operation::Bridge
        }
        _ => bail!("unsupported Herdr request"),
    })
}

async fn request() -> Result<Operation> {
    ensure!(
        !std::io::stdin().is_terminal() && !std::io::stdout().is_terminal(),
        "native SSH requires pipes"
    );
    let command = std::env::var("SSH_ORIGINAL_COMMAND")
        .map_err(|_| anyhow::anyhow!("unsupported Herdr request"))?;
    ensure!(command.len() <= MAX_REQUEST, "unsupported Herdr request");
    if command != "/bin/sh -s" {
        return classify(false, command.as_bytes());
    }
    let (tx, rx) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let result = std::io::stdin()
            .take(MAX_REQUEST as u64 + 1)
            .read_to_end(&mut bytes);
        let _ = tx.send(result.map(|_| bytes));
    });
    let bytes = timeout(Duration::from_secs(5), rx).await???;
    classify(true, &bytes)
}

pub async fn run(device_id: String, host_id: String, socket: &Path) -> Result<()> {
    let op = request().await?;
    let mut stream = UnixStream::connect(socket).await?;
    write_frame(
        &mut stream,
        &LocalAttachFrame::NativeDiscover {
            device_id: device_id.clone(),
            host_id: host_id.clone(),
        },
    )
    .await?;
    match timeout(Duration::from_secs(15), read_frame(&mut stream)).await?? {
        Some(LocalAttachFrame::NativeResult(report)) if report.ready() => (),
        _ => bail!("native Host unavailable"),
    }
    drop(stream);
    // This is a virtual endpoint, not the Windows executable path or socket.
    let response = match op {
        Operation::Platform => {
            let os = match std::env::consts::OS {
                "macos" => "Darwin",
                "linux" => "Linux",
                _ => bail!("unsupported Gateway platform"),
            };
            format!("{os}\n{}", std::env::consts::ARCH)
        }
        Operation::Locate => BINARY.to_string(),
        // The Host starts a plain bridge without --idle-timeout-v1, including on Windows.
        Operation::Client => json!({
            "version": NATIVE_HERDR_VERSION, "channel": "stable", "protocol": NATIVE_HERDR_PROTOCOL,
            "endpoint_protocol_generation": 1, "endpoint_capabilities": ["surface_interest", "presentation_effects_fence", "health_check"],
            "remote_host_bridge": true, "remote_bridge_idle_timeout": false, "binary": BINARY, "session": "default"
        }).to_string(),
        Operation::Server => json!({
            "version": NATIVE_HERDR_VERSION, "protocol": NATIVE_HERDR_PROTOCOL, "status": "running", "running": true,
            "session": "default", "socket": "farpilot", "compatible": true, "endpoint_compatible": true,
            "restart_needed": false, "server_binary_stale": false,
            "capabilities": {"endpoint_protocol_generation": 1, "surface_interest": true, "health_check": true,
                "detached_server_daemon": true, "live_handoff": false, "ssh_agent_registration": false}
        }).to_string(),
        Operation::Bridge => {
            let mut stream = UnixStream::connect(socket).await?;
            write_frame(&mut stream, &LocalAttachFrame::NativeAttach { device_id, host_id }).await?;
            return bridge(stream).await;
        }
    };
    let mut out = tokio::io::stdout();
    out.write_all(READY).await?;
    out.write_all(response.as_bytes()).await?;
    out.write_all(b"\n").await?;
    out.flush().await?;
    Ok(())
}

async fn bridge(stream: UnixStream) -> Result<()> {
    let (mut reader, mut writer) = stream.into_split();
    let mut out = tokio::io::stdout();
    out.write_all(READY).await?;
    out.flush().await?;
    // A blocking tokio stdin read would hold runtime shutdown open after a Host disconnect.
    let (tx, mut rx) = mpsc::channel(4);
    std::thread::spawn(move || {
        let mut stdin = std::io::stdin().lock();
        let mut buf = [0u8; 16384];
        loop {
            let read = stdin.read(&mut buf);
            let done = matches!(read, Ok(0) | Err(_));
            if tx.blocking_send(read.map(|n| buf[..n].to_vec())).is_err() || done {
                break;
            }
        }
    });
    let input = async {
        while let Some(data) = rx.recv().await {
            let data = data?;
            if data.is_empty() {
                write_frame(&mut writer, &LocalAttachFrame::Eof).await?;
                return Ok::<_, anyhow::Error>(());
            }
            write_frame(&mut writer, &LocalAttachFrame::Input(data.into())).await?;
        }
        bail!("native input stopped")
    };
    let output = async {
        loop {
            match read_frame(&mut reader).await? {
                Some(LocalAttachFrame::Output(bytes)) => {
                    out.write_all(&bytes).await?;
                    out.flush().await?;
                }
                Some(LocalAttachFrame::Closed) => return Ok(()),
                _ => bail!("native channel failed"),
            }
        }
    };
    tokio::pin!(output);
    tokio::select! {
        result = input => { result?; output.await }
        result = &mut output => result,
    }
}
