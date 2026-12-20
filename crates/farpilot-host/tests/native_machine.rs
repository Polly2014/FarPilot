//! Local-only native Herdr regression. No existing device, profile or SSH server is used.
#![cfg(target_os = "macos")]

use std::net::SocketAddr;
use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Result, ensure};
use async_trait::async_trait;
use bytes::Bytes;
use farpilot_core::identity::HostIdentity;
use farpilot_gateway::attach::{AttachError, AttachIo, AttachService};
use farpilot_gateway::authorized_keys::{AuthorizedDeviceKey, render_authorized_key};
use farpilot_gateway::host_ws::{HostWsState, build_host_ws_router};
use farpilot_gateway::local_attach::{
    LocalAttachFrame, read_frame, serve_local_attach, write_frame,
};
use farpilot_gateway::store::GatewayStore;
use farpilot_host::client::{HostClient, TransportSecurity};
use farpilot_host::herdr::HerdrConfig;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{TcpListener, UnixListener, UnixStream};
use tokio::process::Command;
use tokio::sync::Mutex;
use tokio::time::timeout;

struct LocalIo(Mutex<OwnedReadHalf>, Mutex<OwnedWriteHalf>);

#[async_trait]
impl AttachIo for LocalIo {
    async fn read_input(&self) -> Result<Option<Bytes>> {
        let mut data = vec![0; 32768];
        let count = self.0.lock().await.read(&mut data).await?;
        data.truncate(count);
        Ok((count != 0).then(|| data.into()))
    }
    async fn write_output(&self, bytes: &[u8]) -> Result<()> {
        self.1.lock().await.write_all(bytes).await?;
        Ok(())
    }
    async fn next_resize(&self) -> Result<Option<(u16, u16)>> {
        std::future::pending().await
    }
}

#[tokio::test]
#[ignore = "requires macOS, Herdr TUI 0.9.5 on PATH, and Python 3 with pyte"]
async fn official_machine_add_and_reconnect() -> Result<()> {
    run_lab(false).await
}

#[tokio::test]
#[ignore = "requires macOS OpenSSH, local FarPilot debug binary, Herdr 0.9.5 and pyte"]
async fn openssh_machine_add_and_reopen() -> Result<()> {
    run_lab(true).await
}

async fn run_lab(openssh: bool) -> Result<()> {
    let temp = tempfile::Builder::new().prefix("fp-").tempdir_in("/tmp")?;
    let root = temp.path().canonicalize()?;
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700))?;
    let peer = root.join("peer");
    std::fs::create_dir(&peer)?;
    let store = GatewayStore::connect("sqlite::memory:").await?;
    let identity = HostIdentity::generate();
    let host = store
        .enroll_host("lab", &identity.public_key().to_bytes())
        .await?;
    let state = HostWsState::new(store.clone());
    let broker = state.broker();
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    let router = build_host_ws_router(state);
    let gateway = tokio::spawn(async move {
        axum::serve(
            listener,
            router.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
    });
    let client = HostClient::new(
        &format!("ws://{address}/ws/host"),
        host.id.clone(),
        identity,
        TransportSecurity::AllowInsecureLoopback,
    )?
    .with_native_bridge();
    let connection = client.connect_once().await?;
    let config = HerdrConfig::new(peer.join("herdr-fixture"), None)?;
    let runtime = tokio::spawn(connection.run_herdr(config));
    timeout(Duration::from_secs(5), async {
        while !broker.is_host_online(&host.id).await {
            tokio::task::yield_now().await;
        }
    })
    .await?;
    let invitation = client.create_native_pairing().await?;
    ensure!(
        broker.is_host_online(&host.id).await,
        "invitation replaced running Host"
    );
    let device = store
        .consume_pairing_token_and_add_device(
            &invitation.secret,
            "lab",
            "ssh-ed25519 AAAATEST",
            std::time::SystemTime::now(),
        )
        .await?;
    ensure!(
        device.native_host_id.as_ref() == Some(&host.id),
        "wrong native binding"
    );
    let service = AttachService::new(broker.clone());
    let check_path = root.join("check.sock");
    let check_server = tokio::spawn(serve_local_attach(
        UnixListener::bind(&check_path)?,
        service.clone(),
    ));
    let local = UnixListener::bind(root.join("gateway.sock"))?;
    let driver = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/e2e/native_machine.py");
    let mut command = Command::new("python3");
    command
        .arg(driver.canonicalize()?)
        .current_dir(&root)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap())
        .env("HOME", &root)
        .stdin(Stdio::null())
        .kill_on_drop(true);
    if let Some(path) = std::env::var_os("PYTHONPATH") {
        command.env("PYTHONPATH", path);
    }
    if openssh {
        let binary = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/debug/farpilot")
            .canonicalize()?;
        command
            .arg("--openssh")
            .env("FARPILOT_TEST_BINARY", binary)
            .env(
                "FP_TEST_BINDING",
                render_authorized_key(&AuthorizedDeviceKey {
                    device_id: device.id.clone(),
                    native_host_id: device.native_host_id.clone(),
                    ssh_public_key: device.ssh_public_key.clone(),
                })?,
            )
            .env("FP_TEST_HOST", &host.id);
    }
    let mut test = command.spawn()?;
    let relay = async {
        let mut count = 0;
        loop {
            tokio::select! {
                result = test.wait() => {
                    ensure!(result?.success(), "native Herdr test failed");
                    if openssh {
                        ensure!(count == 0, "OpenSSH must not use the simulated entry");
                    } else {
                        ensure!(count >= 4, "expected setup, UI and reconnect through FarPilot");
                    }
                    break;
                }
                incoming = local.accept() => {
                    if count == 0 {
                        let mut check = UnixStream::connect(&check_path).await?;
                        write_frame(&mut check, &LocalAttachFrame::NativeCheck {
                            device_id: device.id.clone(), host_id: host.id.clone()
                        }).await?;
                        ensure!(matches!(read_frame(&mut check).await?, Some(LocalAttachFrame::NativeResult(report)) if report.ready()),
                            "Host did not confirm readiness through Gateway");
                    }
                    let (read,write) = incoming?.0.into_split();
                    let io = Arc::new(LocalIo(Mutex::new(read), Mutex::new(write)));
                    match service.attach_native(&device.id, &host.id, io).await {
                        // Herdr closes short-lived discovery streams and the lab deliberately
                        // disconnects clients. A final write can race the corresponding EOF.
                        Err(AttachError::Io(error)) if error.downcast_ref::<std::io::Error>()
                            .is_some_and(|e| matches!(e.kind(), std::io::ErrorKind::BrokenPipe | std::io::ErrorKind::ConnectionReset)) => {
                            ensure!(broker.counts().await.1 == 0, "disconnected client retained its channel");
                        }
                        result => result?,
                    }
                    count += 1;
                }
            }
        }
        Ok::<_, anyhow::Error>(())
    };
    let result = timeout(Duration::from_secs(135), relay).await;
    if let Some(pid) = test.id() {
        // Let the driver remove its ephemeral authorization and stop sshd on relay errors.
        Command::new("/bin/kill")
            .args(["-TERM", &pid.to_string()])
            .status()
            .await?;
        timeout(Duration::from_secs(45), test.wait()).await??;
    }
    runtime.abort();
    gateway.abort();
    check_server.abort();
    result??;
    ensure!(broker.counts().await.1 == 0, "dangling relay channel");
    Ok(())
}
