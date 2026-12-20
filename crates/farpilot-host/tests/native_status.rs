use farpilot_host::native::NativeStatus;
use serde_json::json;

#[test]
fn readiness_requires_a_running_compatible_server_with_saved_machine_capabilities() {
    let client = json!({"version":"0.9.5","remote_host_bridge":true,
        "endpoint_protocol_generation":1,"endpoint_capabilities":["surface_interest","health_check"]});
    let mut server = json!({"running":true,"endpoint_compatible":true,
        "capabilities":{"endpoint_protocol_generation":1,"detached_server_daemon":true,
        "surface_interest":true,"health_check":true}});
    assert!(NativeStatus::parse(&client, &server).unwrap().ready());
    server["capabilities"]["health_check"] = json!(false);
    assert!(!NativeStatus::parse(&client, &server).unwrap().ready());
    server["capabilities"]["health_check"] = json!(true);
    server["capabilities"]["endpoint_protocol_generation"] = json!(2);
    assert!(!NativeStatus::parse(&client, &server).unwrap().ready());
    assert!(NativeStatus::parse(&client, &json!({})).is_err());
}

#[test]
fn offline_status_is_not_ready_and_never_publishes_local_paths() {
    let client = json!({"version":"0.9.5","remote_host_bridge":true,
        "endpoint_protocol_generation":1,"endpoint_capabilities":[],"binary":"private-path"});
    let server = json!({"running":false,"socket":"private-socket","capabilities":null});
    let status = NativeStatus::parse(&client, &server).unwrap();
    assert!(!status.ready());
    assert!(!serde_json::to_string(&status).unwrap().contains("private"));
}
