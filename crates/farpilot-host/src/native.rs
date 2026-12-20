//! Fixed Herdr status and bridge operations. No shell or automatic server upgrades.
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use async_trait::async_trait;
use bytes::Bytes;
use farpilot_core::frame::{NATIVE_HERDR_PROTOCOL, NATIVE_HERDR_VERSION, NativeReport};
use serde::Serialize;
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, ChildStdin, ChildStdout};
use tokio::sync::Mutex;
use tokio::time::timeout;

use crate::herdr::{HerdrConfig, HerdrLaunch};
use crate::pty::{PtyFactory, PtySession};

#[derive(Debug, Serialize)]
#[serde(transparent)]
pub struct NativeStatus(pub NativeReport);

impl NativeStatus {
    pub fn parse(client: &Value, server: &Value) -> Result<Self> {
        let running = server["running"]
            .as_bool()
            .context("missing Herdr server state")?;
        let generation = client["endpoint_protocol_generation"]
            .as_u64()
            .context("missing Herdr endpoint generation")?;
        let client_caps = client["endpoint_capabilities"]
            .as_array()
            .context("missing Herdr client capabilities")?;
        let server_caps = &server["capabilities"];
        let shared =
            |name: &str| client_caps.iter().any(|v| v == name) && server_caps[name] == true;
        Ok(Self(NativeReport {
            running,
            client_bridge: client["remote_host_bridge"] == true,
            endpoint_compatible: server["endpoint_compatible"] == true
                && server_caps["endpoint_protocol_generation"].as_u64() == Some(generation),
            detached_server: server_caps["detached_server_daemon"] == true,
            surface_interest: shared("surface_interest"),
            health_check: shared("health_check"),
        }))
    }

    pub fn ready(&self) -> bool {
        self.0.ready()
    }
}

async fn status(target: &HerdrConfig, component: &str) -> Result<Value> {
    let mut cmd = target.launch(0, 0).native_command();
    cmd.args(["status", component, "--json"])
        .stdin(Stdio::null());
    let result = timeout(Duration::from_secs(5), cmd.output())
        .await
        .context("Herdr status timed out")?
        .context("cannot run Herdr status")?;
    ensure!(result.status.success(), "Herdr {component} status failed");
    serde_json::from_slice(&result.stdout).context("invalid Herdr status JSON")
}

pub async fn inspect(config: &HerdrConfig) -> Result<NativeStatus> {
    let client = status(config, "client").await?;
    let server = status(config, "server").await?;
    NativeStatus::parse(&client, &server)
}

pub(crate) async fn inspect_bridge(config: &HerdrConfig) -> Result<NativeStatus> {
    let client = status(config, "client").await?;
    let server = status(config, "server").await?;
    for component in [&client, &server] {
        ensure!(
            component["version"] == NATIVE_HERDR_VERSION
                && component["protocol"] == NATIVE_HERDR_PROTOCOL,
            "unsupported native Herdr version"
        );
    }
    ensure!(
        client["endpoint_protocol_generation"] == 1
            && client["endpoint_capabilities"]
                .as_array()
                .is_some_and(|caps| caps.iter().any(|v| v == "presentation_effects_fence"))
            && client["channel"] == "stable"
            && client["remote_bridge_idle_timeout"] == true
            && server["compatible"] == true
            && server["restart_needed"] == false
            && server["server_binary_stale"] == false,
        "unsupported native Herdr state"
    );
    NativeStatus::parse(&client, &server)
}

pub(crate) struct BridgeFactory;

struct Bridge {
    child: Mutex<Child>,
    input: Mutex<ChildStdin>,
    output: Mutex<ChildStdout>,
}

#[async_trait]
impl PtyFactory for BridgeFactory {
    async fn spawn_herdr(&self, launch: HerdrLaunch) -> Result<Arc<dyn PtySession>> {
        // A PTY would interpret control bytes in the native protocol.
        let mut child = launch
            .native_command()
            .arg("remote-client-bridge")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .context("cannot start Herdr bridge")?;
        Ok(Arc::new(Bridge {
            input: Mutex::new(child.stdin.take().context("missing bridge stdin")?),
            output: Mutex::new(child.stdout.take().context("missing bridge stdout")?),
            child: Mutex::new(child),
        }))
    }
}

#[async_trait]
impl PtySession for Bridge {
    async fn write_input(&self, bytes: &[u8]) -> Result<()> {
        self.input.lock().await.write_all(bytes).await?;
        Ok(())
    }
    async fn read_output(&self, maximum: usize) -> Result<Bytes> {
        let mut data = vec![0; maximum];
        let count = self.output.lock().await.read(&mut data).await?;
        data.truncate(count);
        Ok(data.into())
    }
    async fn resize(&self, _: u16, _: u16) -> Result<()> {
        anyhow::bail!("unexpected PTY resize on native stream")
    }
    async fn close(&self) -> Result<()> {
        let mut child = self.child.lock().await;
        if child.try_wait()?.is_none() {
            child.kill().await?;
        }
        Ok(())
    }
}
