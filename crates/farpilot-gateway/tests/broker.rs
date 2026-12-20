use std::time::Duration;

use farpilot_core::frame::NativeReport;
use farpilot_core::frame::{ControlFrame, SessionCloseReason, TerminalFrame};
use farpilot_core::limits::{MAX_CHANNELS_PER_HOST, MAX_PENDING_BYTES_PER_CHANNEL};
use farpilot_gateway::broker::{AttachEvent, BrokerError, HostCommand, SessionBroker};
use farpilot_gateway::store::GatewayStore;

async fn authorized_broker() -> (
    SessionBroker,
    farpilot_gateway::store::HostRecord,
    farpilot_gateway::store::DeviceRecord,
) {
    let store = GatewayStore::connect("sqlite::memory:").await.unwrap();
    let host = store
        .enroll_host("Company DevBox", b"host-public-key")
        .await
        .unwrap();
    let device = store
        .add_device("Baoli MacBook", "ssh-ed25519 AAAATEST")
        .await
        .unwrap();
    store.grant_device(&device.id, &host.id).await.unwrap();
    (SessionBroker::new(store), host, device)
}

#[tokio::test]
async fn native_open_never_falls_back_to_a_terminal() {
    let (broker, host, device) = authorized_broker().await;
    let mut legacy = broker.register_host(&host.id).await;
    assert!(matches!(
        broker.open_native(&device.id, &host.id).await,
        Err(BrokerError::NativeUnsupported)
    ));
    assert!(legacy.try_recv().is_err());
    let mut checks_only = broker.register_native_host(&host.id).await;
    assert!(matches!(
        broker.open_native(&device.id, &host.id).await,
        Err(BrokerError::NativeUnsupported)
    ));
    assert!(checks_only.try_recv().is_err());
    let mut bridge = broker.register_bridge_host(&host.id).await;
    assert!(matches!(
        broker.open_native("other", &host.id).await,
        Err(BrokerError::Unauthorized)
    ));
    assert!(bridge.try_recv().is_err());
    let terminal = broker.open(&device.id, &host.id, 80, 24).await.unwrap();
    assert!(matches!(
        bridge.recv().await,
        Some(HostCommand::Control(ControlFrame::SessionOpen { .. }))
    ));
    drop(terminal);
    let open = broker.open_native(&device.id, &host.id);
    tokio::pin!(open);
    let request = tokio::select! {
        cmd = bridge.recv() => cmd,
        _ = &mut open => panic!("missing preflight"),
    };
    let Some(HostCommand::Control(ControlFrame::NativeCheck { request_id })) = request else {
        panic!("expected readiness probe")
    };
    bridge
        .send_control(ControlFrame::NativeResult {
            request_id,
            status: None,
        })
        .await
        .unwrap();
    assert!(matches!(open.await, Err(BrokerError::NativeUnavailable)));
    assert!(bridge.try_recv().is_err());
}

#[tokio::test]
async fn native_probe_checks_grants_generation_and_request_id() {
    let (broker, host, device) = authorized_broker().await;
    let mut old = broker.register_host(&host.id).await;
    assert_eq!(
        broker.native_status("other", &host.id).await,
        Err(BrokerError::Unauthorized)
    );
    assert_eq!(
        broker.native_status(&device.id, &host.id).await,
        Err(BrokerError::NativeUnsupported)
    );
    assert!(old.try_recv().is_err());
    let mut registered = broker.register_native_host(&host.id).await;
    let query = broker.native_status(&device.id, &host.id);
    tokio::pin!(query);
    let cmd = tokio::select! {
        cmd = registered.recv() => cmd,
        _ = &mut query => panic!("probe returned before Host response"),
    };
    let Some(HostCommand::Control(ControlFrame::NativeCheck { request_id })) = cmd else {
        panic!("missing native check")
    };
    let report = NativeReport {
        running: true,
        client_bridge: true,
        endpoint_compatible: true,
        detached_server: true,
        surface_interest: true,
        health_check: true,
    };
    let reply = |id| ControlFrame::NativeResult {
        request_id: id,
        status: Some(report),
    };
    assert_eq!(
        old.send_control(reply(request_id)).await,
        Err(BrokerError::StaleHostGeneration)
    );
    assert_eq!(
        registered.send_control(reply(uuid::Uuid::new_v4())).await,
        Err(BrokerError::InvalidHostFrame)
    );
    assert_eq!(
        broker.native_status(&device.id, &host.id).await,
        Err(BrokerError::HostBusy)
    );
    registered.send_control(reply(request_id)).await.unwrap();
    assert_eq!(query.await.unwrap(), report);
    assert_eq!(broker.counts().await, (1, 0));
}

#[tokio::test]
async fn replacement_cancels_pending_status_without_reusing_an_old_answer() {
    let (broker, host, device) = authorized_broker().await;
    let mut registered = broker.register_native_host(&host.id).await;
    let query = broker.native_status(&device.id, &host.id);
    tokio::pin!(query);
    tokio::select! {
        _ = registered.recv() => (),
        _ = &mut query => panic!("probe returned before Host response"),
    }
    let _replacement = broker.register_host(&host.id).await;
    assert_eq!(query.await, Err(BrokerError::HostOffline));
}

#[tokio::test]
async fn native_probe_rechecks_authorization_before_releasing_the_answer() {
    let store = GatewayStore::connect("sqlite::memory:").await.unwrap();
    let host = store.enroll_host("Lab", b"test-host").await.unwrap();
    let device = store
        .add_device("Lab", "ssh-ed25519 AAAATEST")
        .await
        .unwrap();
    store.grant_device(&device.id, &host.id).await.unwrap();
    let broker = SessionBroker::new(store.clone());
    let mut registered = broker.register_native_host(&host.id).await;
    let query = broker.native_status(&device.id, &host.id);
    tokio::pin!(query);
    let cmd = tokio::select! {
        cmd = registered.recv() => cmd,
        _ = &mut query => panic!("unexpected early response"),
    };
    let Some(HostCommand::Control(ControlFrame::NativeCheck { request_id })) = cmd else {
        panic!("missing native check")
    };
    store.revoke_device(&device.id).await.unwrap();
    registered
        .send_control(ControlFrame::NativeResult {
            request_id,
            status: None,
        })
        .await
        .unwrap();
    assert_eq!(query.await, Err(BrokerError::Unauthorized));
}

#[tokio::test]
async fn timed_out_check_cannot_complete_the_next_probe() {
    let (broker, host, device) = authorized_broker().await;
    let mut registered = broker.register_native_host(&host.id).await;
    let first = broker.native_status(&device.id, &host.id);
    tokio::pin!(first);
    let cmd = tokio::select! {
        cmd = registered.recv() => cmd,
        _ = &mut first => panic!("unexpected early response"),
    };
    let Some(HostCommand::Control(ControlFrame::NativeCheck { request_id: old })) = cmd else {
        panic!("missing native check")
    };
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(13)).await;
    assert_eq!(first.await, Err(BrokerError::NativeTimeout));
    tokio::time::resume();
    let second = broker.native_status(&device.id, &host.id);
    tokio::pin!(second);
    let cmd = tokio::select! {
        cmd = registered.recv() => cmd,
        _ = &mut second => panic!("unexpected early response"),
    };
    let Some(HostCommand::Control(ControlFrame::NativeCheck { request_id })) = cmd else {
        panic!("missing native check")
    };
    assert_eq!(
        registered
            .send_control(ControlFrame::NativeResult {
                request_id: old,
                status: None
            })
            .await,
        Err(BrokerError::InvalidHostFrame)
    );
    registered
        .send_control(ControlFrame::NativeResult {
            request_id,
            status: None,
        })
        .await
        .unwrap();
    assert_eq!(second.await, Err(BrokerError::NativeUnavailable));
}

#[tokio::test]
async fn authorized_channel_routes_control_and_terminal_frames() {
    let (broker, host, device) = authorized_broker().await;
    let mut registered = broker.register_host(&host.id).await;
    let mut attach = broker.open(&device.id, &host.id, 120, 40).await.unwrap();

    let HostCommand::Control(ControlFrame::SessionOpen {
        channel_id,
        device_id,
        cols,
        rows,
    }) = registered.recv().await.unwrap()
    else {
        panic!("expected SessionOpen");
    };
    assert_eq!(channel_id, attach.channel_id());
    assert_eq!(device_id, device.id);
    assert_eq!((cols, rows), (120, 40));

    registered
        .send_control(ControlFrame::SessionOpened { channel_id })
        .await
        .unwrap();
    assert_eq!(attach.recv().await, Some(AttachEvent::Opened));

    attach.send_terminal(b"input").await.unwrap();
    let HostCommand::Terminal(frame) = registered.recv().await.unwrap() else {
        panic!("expected terminal input");
    };
    assert_eq!(&frame.payload[..], b"input");

    registered
        .send_terminal(TerminalFrame {
            channel_id,
            payload: b"output".as_slice().into(),
        })
        .await
        .unwrap();
    assert_eq!(
        attach.recv().await,
        Some(AttachEvent::Terminal(b"output".as_slice().into()))
    );
}

#[tokio::test]
async fn unauthorized_or_offline_hosts_are_refused() {
    let (broker, host, _device) = authorized_broker().await;
    let stranger = "device_stranger";

    assert_eq!(
        broker.open(stranger, &host.id, 80, 24).await.unwrap_err(),
        BrokerError::Unauthorized
    );

    let store = GatewayStore::connect("sqlite::memory:").await.unwrap();
    let offline_host = store.enroll_host("Offline", b"offline-key").await.unwrap();
    let offline_device = store
        .add_device("Device", "ssh-ed25519 OFFLINE")
        .await
        .unwrap();
    store
        .grant_device(&offline_device.id, &offline_host.id)
        .await
        .unwrap();
    let offline_broker = SessionBroker::new(store);
    assert_eq!(
        offline_broker
            .open(&offline_device.id, &offline_host.id, 80, 24)
            .await
            .unwrap_err(),
        BrokerError::HostOffline
    );
}

#[tokio::test]
async fn host_channel_limit_is_enforced_with_unique_ids() {
    let (broker, host, device) = authorized_broker().await;
    let _registered = broker.register_host(&host.id).await;
    let mut ids = std::collections::HashSet::new();
    let mut handles = Vec::new();

    for _ in 0..MAX_CHANNELS_PER_HOST {
        let handle = broker.open(&device.id, &host.id, 80, 24).await.unwrap();
        assert!(ids.insert(handle.channel_id()));
        handles.push(handle);
    }
    assert_eq!(
        broker.open(&device.id, &host.id, 80, 24).await.unwrap_err(),
        BrokerError::LimitExceeded
    );
    drop(handles);
}

#[tokio::test]
async fn host_disconnect_marks_offline_and_closes_channels() {
    let (broker, host, device) = authorized_broker().await;
    let registered = broker.register_host(&host.id).await;
    let mut attach = broker.open(&device.id, &host.id, 80, 24).await.unwrap();

    registered.disconnect().await;

    assert!(!broker.is_host_online(&host.id).await);
    assert_eq!(
        attach.recv().await,
        Some(AttachEvent::Closed(SessionCloseReason::HostDisconnected))
    );
    assert_eq!(broker.counts().await, (0, 0));
}

#[tokio::test]
async fn disconnect_and_replacement_close_old_channels_without_replay() {
    let (broker, host, device) = authorized_broker().await;
    let first = broker.register_host(&host.id).await;
    let mut attach = broker.open(&device.id, &host.id, 80, 24).await.unwrap();
    let channel_id = attach.channel_id();

    let mut replacement = broker.register_host(&host.id).await;
    assert_eq!(
        attach.recv().await,
        Some(AttachEvent::Closed(SessionCloseReason::HostDisconnected))
    );
    assert!(replacement.try_recv().is_err());
    assert_eq!(
        broker
            .route_host_control(
                &host.id,
                replacement.generation(),
                ControlFrame::SessionOpened { channel_id }
            )
            .await,
        Err(BrokerError::UnknownChannel)
    );
    drop(first);
}

#[tokio::test]
async fn slow_client_closes_only_its_channel() {
    let (broker, host, device) = authorized_broker().await;
    let mut registered = broker.register_host(&host.id).await;
    let mut attach = broker.open(&device.id, &host.id, 80, 24).await.unwrap();
    let channel_id = attach.channel_id();
    let _ = registered.recv().await;

    let chunk = vec![b'x'; MAX_PENDING_BYTES_PER_CHANNEL / 4];
    for _ in 0..4 {
        registered
            .send_terminal(TerminalFrame {
                channel_id,
                payload: chunk.clone().into(),
            })
            .await
            .unwrap();
    }
    assert_eq!(
        registered
            .send_terminal(TerminalFrame {
                channel_id,
                payload: vec![b'y'; 1].into(),
            })
            .await,
        Err(BrokerError::SlowConsumer)
    );
    assert!(broker.is_host_online(&host.id).await);
    assert_eq!(
        tokio::time::timeout(Duration::from_millis(100), registered.recv())
            .await
            .expect("Host must receive a slow-consumer close"),
        Some(HostCommand::Control(ControlFrame::SessionClose {
            channel_id,
            reason: SessionCloseReason::SlowConsumer,
        }))
    );

    for _ in 0..4 {
        assert!(matches!(
            attach.recv().await,
            Some(AttachEvent::Terminal(_))
        ));
    }
    assert_eq!(
        attach.recv().await,
        Some(AttachEvent::Closed(SessionCloseReason::SlowConsumer))
    );
}

#[tokio::test]
async fn full_host_command_queue_still_removes_a_slow_channel() {
    let (broker, host, device) = authorized_broker().await;
    let registered = broker.register_host(&host.id).await;
    let mut attach = broker.open(&device.id, &host.id, 80, 24).await.unwrap();
    let channel_id = attach.channel_id();

    for _ in 0..63 {
        attach.send_terminal(b"queued input").await.unwrap();
    }

    let chunk = vec![b'x'; MAX_PENDING_BYTES_PER_CHANNEL / 4];
    for _ in 0..4 {
        registered
            .send_terminal(TerminalFrame {
                channel_id,
                payload: chunk.clone().into(),
            })
            .await
            .unwrap();
    }
    assert_eq!(
        registered
            .send_terminal(TerminalFrame {
                channel_id,
                payload: vec![b'y'; 1].into(),
            })
            .await,
        Err(BrokerError::HostBusy)
    );
    assert_eq!(broker.counts().await, (1, 0));

    for _ in 0..4 {
        assert!(matches!(
            attach.recv().await,
            Some(AttachEvent::Terminal(_))
        ));
    }
    assert_eq!(
        attach.recv().await,
        Some(AttachEvent::Closed(SessionCloseReason::SlowConsumer))
    );
}
