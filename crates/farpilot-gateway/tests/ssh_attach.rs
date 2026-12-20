use std::path::Path;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use bytes::Bytes;
use farpilot_core::frame::{ControlFrame, TerminalFrame};
use farpilot_gateway::attach::{AttachIo, AttachService};
use farpilot_gateway::authorized_keys::{
    AuthorizedDeviceKey, AuthorizedKeysError, render_authorized_key, write_authorized_keys,
};
use farpilot_gateway::broker::{HostCommand, SessionBroker};
use farpilot_gateway::local_attach::{LocalAttachFrame, read_frame, write_frame};
use farpilot_gateway::store::GatewayStore;
use tempfile::tempdir;
use tokio::sync::{Mutex as AsyncMutex, mpsc};

#[test]
fn authorized_key_is_restricted_to_one_validated_device_command() {
    let rendered = render_authorized_key(&AuthorizedDeviceKey {
        native_host_id: None,
        device_id: "device_0123456789abcdef0123456789abcdef".into(),
        ssh_public_key: "ssh-ed25519 AAAATEST".into(),
    })
    .unwrap();

    assert_eq!(
        rendered,
        "restrict,pty,command=\"/usr/local/bin/farpilot gateway attach --device-id device_0123456789abcdef0123456789abcdef\" ssh-ed25519 AAAATEST FarPilot-device_0123456789abcdef0123456789abcdef"
    );
    assert_eq!(
        render_authorized_key(&AuthorizedDeviceKey {
            native_host_id: None,
            device_id: "device_bad; touch /tmp/pwned".into(),
            ssh_public_key: "ssh-ed25519 AAAATEST".into(),
        }),
        Err(AuthorizedKeysError::InvalidDeviceId)
    );
}

#[test]
fn authorized_keys_writer_atomically_replaces_managed_file() {
    let directory = tempdir().unwrap();
    let path = directory.path().join("authorized_keys");
    std::fs::write(&path, "stale unmanaged line\n").unwrap();
    let keys = [AuthorizedDeviceKey {
        native_host_id: None,
        device_id: "device_0123456789abcdef0123456789abcdef".into(),
        ssh_public_key: "ssh-ed25519 AAAATEST".into(),
    }];

    write_authorized_keys(&path, &keys).unwrap();

    let contents = std::fs::read_to_string(&path).unwrap();
    assert!(!contents.contains("stale unmanaged"));
    assert_eq!(contents.lines().count(), 1);
    assert!(!Path::new(&path.with_extension("tmp")).exists());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
}

#[tokio::test]
async fn local_attach_frames_round_trip_without_losing_binary_bytes() {
    let (mut client, mut server) = tokio::io::duplex(1024);
    let writer = tokio::spawn(async move {
        write_frame(
            &mut client,
            &LocalAttachFrame::Hello {
                device_id: "device_0123456789abcdef0123456789abcdef".into(),
                cols: 80,
                rows: 24,
            },
        )
        .await
        .unwrap();
        write_frame(
            &mut client,
            &LocalAttachFrame::Input(Bytes::from_static(&[0, 1, 2, 255])),
        )
        .await
        .unwrap();
    });

    assert_eq!(
        read_frame(&mut server).await.unwrap(),
        Some(LocalAttachFrame::Hello {
            device_id: "device_0123456789abcdef0123456789abcdef".into(),
            cols: 80,
            rows: 24,
        })
    );
    assert_eq!(
        read_frame(&mut server).await.unwrap(),
        Some(LocalAttachFrame::Input(Bytes::from_static(&[0, 1, 2, 255])))
    );
    writer.await.unwrap();
}

struct FakeIo {
    input: AsyncMutex<mpsc::Receiver<Bytes>>,
    resize: AsyncMutex<mpsc::Receiver<(u16, u16)>>,
    output: Arc<Mutex<Vec<u8>>>,
}

#[async_trait]
impl AttachIo for FakeIo {
    async fn read_input(&self) -> anyhow::Result<Option<Bytes>> {
        Ok(self.input.lock().await.recv().await)
    }

    async fn write_output(&self, bytes: &[u8]) -> anyhow::Result<()> {
        self.output.lock().unwrap().extend_from_slice(bytes);
        Ok(())
    }

    async fn next_resize(&self) -> anyhow::Result<Option<(u16, u16)>> {
        Ok(self.resize.lock().await.recv().await)
    }
}

#[tokio::test]
async fn explicit_native_target_never_selects_a_different_authorized_host() {
    let store = GatewayStore::connect("sqlite::memory:").await.unwrap();
    let device = store
        .add_device("Lab", "ssh-ed25519 AAAATEST")
        .await
        .unwrap();
    let a = store.enroll_host("A", b"host-a").await.unwrap();
    let b = store.enroll_host("B", b"host-b").await.unwrap();
    store.grant_device(&device.id, &a.id).await.unwrap();
    let broker = SessionBroker::new(store);
    let mut online = broker.register_host(&a.id).await;
    let service = AttachService::new(broker);
    let io = Arc::new(FakeIo {
        input: AsyncMutex::new(mpsc::channel(1).1),
        resize: AsyncMutex::new(mpsc::channel(1).1),
        output: Arc::default(),
    });
    let result = service
        .attach_host(&device.id, &b.id, io.clone(), 80, 24)
        .await;
    assert!(matches!(
        result,
        Err(farpilot_gateway::attach::AttachError::Broker(
            farpilot_gateway::broker::BrokerError::Unauthorized
        ))
    ));
    assert!(matches!(
        online.try_recv(),
        Err(mpsc::error::TryRecvError::Empty)
    ));
    assert!(io.output.lock().unwrap().is_empty());
}

#[tokio::test]
async fn explicit_target_skips_picker_with_two_authorized_hosts() {
    let store = GatewayStore::connect("sqlite::memory:").await.unwrap();
    let device = store
        .add_device("Lab", "ssh-ed25519 AAAATEST")
        .await
        .unwrap();
    let a = store.enroll_host("A", b"host-a").await.unwrap();
    let b = store.enroll_host("B", b"host-b").await.unwrap();
    for id in [&a.id, &b.id] {
        store.grant_device(&device.id, id).await.unwrap();
    }
    let broker = SessionBroker::new(store);
    let mut first = broker.register_host(&a.id).await;
    let mut second = broker.register_host(&b.id).await;
    let service = AttachService::new(broker);
    let (input_tx, input_rx) = mpsc::channel(1);
    let (_resize_tx, resize_rx) = mpsc::channel(1);
    let output = Arc::new(Mutex::new(Vec::new()));
    let io = Arc::new(FakeIo {
        input: AsyncMutex::new(input_rx),
        resize: AsyncMutex::new(resize_rx),
        output: output.clone(),
    });
    let attach =
        tokio::spawn(async move { service.attach_host(&device.id, &b.id, io, 80, 24).await });
    let command = tokio::time::timeout(std::time::Duration::from_secs(2), second.recv())
        .await
        .unwrap();
    assert!(matches!(
        command,
        Some(HostCommand::Control(ControlFrame::SessionOpen { .. }))
    ));
    assert!(matches!(
        first.try_recv(),
        Err(mpsc::error::TryRecvError::Empty)
    ));
    assert!(output.lock().unwrap().is_empty());
    drop(input_tx);
    attach.await.unwrap().unwrap();
}

#[tokio::test]
async fn broken_native_client_releases_the_channel_without_requesting_a_pty() {
    check_native_disconnect(false).await;
}

#[tokio::test]
async fn revocation_closes_an_idle_native_stream() {
    check_native_disconnect(true).await;
}

async fn check_native_disconnect(revoke: bool) {
    struct BrokenInput(bool);
    #[async_trait]
    impl AttachIo for BrokenInput {
        async fn read_input(&self) -> anyhow::Result<Option<Bytes>> {
            if self.0 {
                return std::future::pending().await;
            }
            anyhow::bail!("client disconnected")
        }
        async fn write_output(&self, _: &[u8]) -> anyhow::Result<()> {
            panic!("unexpected native output")
        }
        async fn next_resize(&self) -> anyhow::Result<Option<(u16, u16)>> {
            panic!("native streams have no PTY")
        }
    }
    let store = GatewayStore::connect("sqlite::memory:").await.unwrap();
    let device = store
        .add_device("Lab", "ssh-ed25519 AAAATEST")
        .await
        .unwrap();
    let host = store.enroll_host("Lab", b"test-host").await.unwrap();
    store.grant_device(&device.id, &host.id).await.unwrap();
    let broker = SessionBroker::new(store.clone());
    let service = AttachService::new(broker.clone());
    let mut registered = broker.register_bridge_host(&host.id).await;
    let attach = service.attach_native(&device.id, &host.id, Arc::new(BrokenInput(revoke)));
    tokio::pin!(attach);
    let request = tokio::select! {
        cmd = registered.recv() => cmd,
        _ = &mut attach => panic!("missing readiness probe"),
    };
    let Some(HostCommand::Control(ControlFrame::NativeCheck { request_id })) = request else {
        panic!("expected readiness probe")
    };
    registered
        .send_control(ControlFrame::NativeResult {
            request_id,
            status: Some(farpilot_core::frame::NativeReport {
                running: true,
                client_bridge: true,
                endpoint_compatible: true,
                detached_server: true,
                surface_interest: true,
                health_check: true,
            }),
        })
        .await
        .unwrap();
    let mut survivor = None;
    let open = if revoke {
        let open = tokio::select! {
            cmd = registered.recv() => cmd.unwrap(),
            _ = &mut attach => panic!("channel closed before revocation"),
        };
        let kept = store
            .add_device("Other client", "ssh-ed25519 AAAAOTHER")
            .await
            .unwrap();
        store.grant_device(&kept.id, &host.id).await.unwrap();
        let channel = broker.open(&kept.id, &host.id, 80, 24).await.unwrap();
        assert!(
            matches!(registered.try_recv(), Ok(HostCommand::Control(ControlFrame::SessionOpen {channel_id, ..})) if channel_id == channel.channel_id())
        );
        survivor = Some(channel);
        store.revoke_device(&device.id).await.unwrap();
        assert!(
            tokio::time::timeout(std::time::Duration::from_secs(5), attach)
                .await
                .unwrap()
                .is_err()
        );
        open
    } else {
        assert!(attach.await.is_err());
        registered.try_recv().unwrap()
    };
    let HostCommand::Control(ControlFrame::NativeOpen { channel_id, .. }) = open else {
        panic!("expected native open")
    };
    assert_eq!(broker.counts().await, (1, usize::from(revoke)));
    assert!(
        matches!(registered.try_recv(), Ok(HostCommand::Control(ControlFrame::SessionClose {channel_id: id, ..})) if id == channel_id)
    );
    if let Some(mut kept) = survivor {
        let id = kept.channel_id();
        kept.send_terminal(b"still-connected").await.unwrap();
        assert!(
            matches!(registered.try_recv(), Ok(HostCommand::Terminal(frame)) if frame.channel_id == id && frame.payload.as_ref() == b"still-connected")
        );
        registered
            .send_terminal(TerminalFrame {
                channel_id: id,
                payload: Bytes::from_static(b"ok"),
            })
            .await
            .unwrap();
        assert_eq!(
            kept.recv().await,
            Some(farpilot_gateway::broker::AttachEvent::Terminal(
                Bytes::from_static(b"ok")
            ))
        );
        kept.close(farpilot_core::frame::SessionCloseReason::ClientClosed)
            .await
            .unwrap();
        assert_eq!(broker.counts().await, (1, 0));
    }
}

#[tokio::test]
async fn attach_bridge_forwards_terminal_bytes_and_resize() {
    let store = GatewayStore::connect("sqlite::memory:").await.unwrap();
    let host = store
        .enroll_host("Lab DevBox", b"host-public-key")
        .await
        .unwrap();
    let device = store
        .add_device("Lab client", "ssh-ed25519 AAAATEST")
        .await
        .unwrap();
    store.grant_device(&device.id, &host.id).await.unwrap();
    let broker = SessionBroker::new(store);
    let mut registered = broker.register_host(&host.id).await;
    let service = AttachService::new(broker);
    let (input_tx, input_rx) = mpsc::channel(4);
    let (resize_tx, resize_rx) = mpsc::channel(4);
    let output = Arc::new(Mutex::new(Vec::new()));
    let io = Arc::new(FakeIo {
        input: AsyncMutex::new(input_rx),
        resize: AsyncMutex::new(resize_rx),
        output: output.clone(),
    });

    let attach = tokio::spawn({
        let device_id = device.id.clone();
        async move { service.attach_device(&device_id, io, 80, 24).await }
    });
    let HostCommand::Control(ControlFrame::SessionOpen { channel_id, .. }) =
        registered.recv().await.unwrap()
    else {
        panic!("expected SessionOpen");
    };
    registered
        .send_control(ControlFrame::SessionOpened { channel_id })
        .await
        .unwrap();
    input_tx.send(Bytes::from_static(b"answer")).await.unwrap();
    resize_tx.send((120, 40)).await.unwrap();

    let mut saw_input = false;
    let mut saw_resize = false;
    while !saw_input || !saw_resize {
        match registered.recv().await.unwrap() {
            HostCommand::Terminal(frame) => {
                assert_eq!(&frame.payload[..], b"answer");
                saw_input = true;
            }
            HostCommand::Control(ControlFrame::TerminalResize { cols, rows, .. }) => {
                assert_eq!((cols, rows), (120, 40));
                saw_resize = true;
            }
            other => panic!("unexpected Host command: {other:?}"),
        }
    }
    registered
        .send_terminal(TerminalFrame {
            channel_id,
            payload: Bytes::from_static(b"screen"),
        })
        .await
        .unwrap();
    registered
        .send_control(ControlFrame::SessionExited {
            channel_id,
            exit_code: Some(0),
        })
        .await
        .unwrap();

    attach.await.unwrap().unwrap();
    assert_eq!(&*output.lock().unwrap(), b"screen");
}
