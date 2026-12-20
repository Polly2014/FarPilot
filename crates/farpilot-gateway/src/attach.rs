use std::sync::Arc;

use async_trait::async_trait;
use bytes::Bytes;
use farpilot_core::frame::{NativeReport, SessionCloseReason, SessionRefusalReason};
use thiserror::Error;

use crate::broker::{AttachEvent, AttachHandle, BrokerError, SessionBroker};
use crate::store::HostRecord;

#[async_trait]
pub trait AttachIo: Send + Sync {
    async fn read_input(&self) -> anyhow::Result<Option<Bytes>>;
    async fn write_output(&self, bytes: &[u8]) -> anyhow::Result<()>;
    async fn next_resize(&self) -> anyhow::Result<Option<(u16, u16)>>;
}

#[derive(Clone)]
pub struct AttachService {
    broker: SessionBroker,
}

impl AttachService {
    pub fn new(broker: SessionBroker) -> Self {
        Self { broker }
    }

    pub async fn native_status(
        &self,
        device_id: &str,
        host_id: &str,
    ) -> Result<NativeReport, BrokerError> {
        self.broker.native_status(device_id, host_id).await
    }

    pub(crate) async fn bridge_status(
        &self,
        device_id: &str,
        host_id: &str,
    ) -> Result<NativeReport, BrokerError> {
        Ok(self
            .broker
            .probe(
                device_id,
                host_id,
                farpilot_core::frame::NativeSupport::Bridge,
            )
            .await?
            .0)
    }

    pub async fn attach_device(
        &self,
        device_id: &str,
        io: Arc<dyn AttachIo>,
        cols: u16,
        rows: u16,
    ) -> Result<(), AttachError> {
        let hosts = self.broker.available_hosts_for_device(device_id).await?;
        let host = select_host(&hosts, io.as_ref()).await?;
        self.attach_host(device_id, &host.id, io, cols, rows).await
    }

    /// A protocol stream must never contain a host picker or fall back to a different host.
    pub async fn attach_host(
        &self,
        device_id: &str,
        host_id: &str,
        io: Arc<dyn AttachIo>,
        cols: u16,
        rows: u16,
    ) -> Result<(), AttachError> {
        let mut handle = self.broker.open(device_id, host_id, cols, rows).await?;
        Self::relay(&mut handle, io, true).await
    }

    pub async fn attach_native(
        &self,
        device_id: &str,
        host_id: &str,
        io: Arc<dyn AttachIo>,
    ) -> Result<(), AttachError> {
        let mut handle = self.broker.open_native(device_id, host_id).await?;
        let monitor = async {
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                if let Err(error) = self.broker.check_grant(device_id, host_id).await {
                    return error;
                }
            }
        };
        tokio::select! {
            result = Self::relay(&mut handle, io, false) => result,
            error = monitor => {
                let _ = handle.close(SessionCloseReason::ClientClosed).await;
                Err(error.into())
            }
        }
    }

    async fn relay(
        handle: &mut AttachHandle,
        io: Arc<dyn AttachIo>,
        terminal: bool,
    ) -> Result<(), AttachError> {
        let result = Self::forward(handle, io.as_ref(), terminal).await;
        if matches!(result, Err(AttachError::Io(_) | AttachError::Broker(_))) {
            // Preserve the original failure if the Host has already removed the channel.
            let _ = handle.close(SessionCloseReason::ClientClosed).await;
        }
        result
    }

    async fn forward(
        handle: &mut AttachHandle,
        io: &dyn AttachIo,
        terminal: bool,
    ) -> Result<(), AttachError> {
        loop {
            tokio::select! {
                input = io.read_input() => {
                    match input? {
                        Some(bytes) => handle.send_terminal(&bytes).await?,
                        None => {
                            let _ = handle.close(SessionCloseReason::ClientClosed).await;
                            return Ok(());
                        }
                    }
                }
                resize = io.next_resize(), if terminal => {
                    if let Some((cols, rows)) = resize? {
                        handle.resize(cols, rows).await?;
                    }
                }
                event = handle.recv() => {
                    match event {
                        Some(AttachEvent::Opened) => {}
                        Some(AttachEvent::Terminal(bytes)) => io.write_output(&bytes).await?,
                        Some(AttachEvent::Refused(reason)) => return Err(AttachError::Refused(reason)),
                        Some(AttachEvent::Closed(_)) | None => return Ok(()),
                    }
                }
            }
        }
    }
}

async fn select_host(hosts: &[HostRecord], io: &dyn AttachIo) -> Result<HostRecord, AttachError> {
    match hosts {
        [] => Err(AttachError::NoOnlineHost),
        [host] => Ok(host.clone()),
        hosts => {
            let mut menu = String::from("FarPilot hosts:\r\n");
            for (index, host) in hosts.iter().enumerate() {
                menu.push_str(&format!("  {}. {}\r\n", index + 1, host.display_name));
            }
            menu.push_str("Select host: ");
            io.write_output(menu.as_bytes()).await?;
            let selection = io
                .read_input()
                .await?
                .ok_or(AttachError::InvalidSelection)?;
            let selection = std::str::from_utf8(&selection)
                .map_err(|_| AttachError::InvalidSelection)?
                .trim()
                .parse::<usize>()
                .map_err(|_| AttachError::InvalidSelection)?;
            hosts
                .get(selection.saturating_sub(1))
                .cloned()
                .ok_or(AttachError::InvalidSelection)
        }
    }
}

#[derive(Debug, Error)]
pub enum AttachError {
    #[error("no authorized Host is online")]
    NoOnlineHost,
    #[error("Host selection is invalid")]
    InvalidSelection,
    #[error("Host refused the session: {0:?}")]
    Refused(SessionRefusalReason),
    #[error("terminal I/O failed")]
    Io(#[from] anyhow::Error),
    #[error("session broker failed")]
    Broker(#[from] BrokerError),
}
