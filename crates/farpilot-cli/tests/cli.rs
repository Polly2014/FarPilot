use std::process::Command;

fn farpilot() -> Command {
    Command::new(env!("CARGO_BIN_EXE_farpilot"))
}

#[test]
#[cfg(unix)]
fn native_ssh_rejects_unknown_requests_before_connecting() {
    for request in [
        "",
        "remote-client-bridge",
        "echo remote-client-bridge; id",
        "/bin/sh -s",
    ] {
        let output = farpilot()
            .args([
                "gateway",
                "native-ssh",
                "--device-id",
                "device_lab",
                "--host-id",
                "host_lab",
                "--socket",
                "/nonexistent/test.sock",
            ])
            .env("SSH_ORIGINAL_COMMAND", request)
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        assert!(String::from_utf8_lossy(&output.stderr).contains("unsupported Herdr request"));
    }
}

#[test]
fn planned_command_surface_is_present() {
    for args in [
        vec!["host", "setup", "--help"],
        vec!["host", "start", "--help"],
        vec!["host", "run-managed", "--help"],
        vec!["host", "pair", "--help"],
        vec!["host", "status", "--help"],
        vec!["host", "native-check", "--help"],
        vec!["gateway", "serve", "--help"],
        #[cfg(unix)]
        vec!["gateway", "native-check", "--help"],
        vec!["gateway", "enrollment", "create", "--help"],
        vec!["gateway", "attach", "--help"],
        vec!["pair", "--help"],
        vec!["devices", "--help"],
        vec!["revoke", "--help"],
    ] {
        let output = farpilot().args(args).output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn host_setup_rejects_non_https_gateway_before_network_access() {
    let output = farpilot()
        .args([
            "host",
            "setup",
            "--gateway",
            "http://gateway.example.com",
            "--enrollment-code",
            "code",
            "--name",
            "Company DevBox",
        ])
        .output()
        .unwrap();

    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("https"));
}

#[test]
fn host_status_json_is_sanitized_without_local_configuration() {
    let temporary = tempfile::tempdir().unwrap();
    let output = farpilot()
        .args(["host", "status", "--json"])
        .env("LOCALAPPDATA", temporary.path())
        .env("XDG_DATA_HOME", temporary.path())
        .output()
        .unwrap();

    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["runner_state"], "not_running");
    assert_eq!(value["host_state"], "unavailable");
    let text = value.to_string().to_lowercase();
    for forbidden in ["gateway", "host_id", "display_name", "herdr_executable"] {
        assert!(!text.contains(forbidden), "leaked {forbidden}");
    }
}

#[test]
fn host_status_distinguishes_partial_enrollment_and_invalid_runtime_state() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join(if cfg!(windows) {
        "FarPilot"
    } else {
        "farpilot"
    });
    std::fs::create_dir_all(root.join("runtime")).unwrap();
    std::fs::write(root.join("host.json"), "{}").unwrap();
    let query = || {
        farpilot()
            .args(["host", "status", "--json"])
            .env("LOCALAPPDATA", temp.path())
            .env("XDG_DATA_HOME", temp.path())
            .output()
            .unwrap()
    };
    let report: serde_json::Value = serde_json::from_slice(&query().stdout).unwrap();
    assert_eq!(report["enrollment"], "incomplete");
    std::fs::write(root.join("runtime/host-status.json"), "not-json").unwrap();
    let result = query();
    assert!(!result.status.success());
    assert!(result.stdout.is_empty());
    assert!(!String::from_utf8_lossy(&result.stderr).contains("not-json"));
}

#[test]
fn enrollment_rejects_empty_stdin_and_unexpected_gateway_paths() {
    for (gateway, message) in [
        ("https://gateway.example.com", "empty enrollment code"),
        ("https://gateway.example.com/other", "HTTPS origin"),
    ] {
        let result = farpilot()
            .args([
                "host",
                "setup",
                "--native",
                "--name",
                "lab",
                "--gateway",
                gateway,
                "--enrollment-code-stdin",
            ])
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        assert!(!result.status.success());
        assert!(String::from_utf8_lossy(&result.stderr).contains(message));
    }
}

#[test]
fn inventory_requires_explicit_database_and_never_creates_it() {
    let dir = tempfile::tempdir().unwrap();
    let result = farpilot()
        .current_dir(dir.path())
        .env_remove("FARPILOT_DATABASE_URL")
        .args(["gateway", "inventory", "--json"])
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("FARPILOT_DATABASE_URL"));
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[test]
fn revoke_rejects_invalid_device_id_before_database_access() {
    let output = farpilot()
        .args(["revoke", "device_bad;pkill", "--yes"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("invalid device ID"));
}

#[test]
fn unknown_flags_fail_closed() {
    let output = farpilot()
        .args(["devices", "--become-admin"])
        .output()
        .unwrap();
    assert!(!output.status.success());
}
