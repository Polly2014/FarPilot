use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::Deserialize;
use url::Url;

#[derive(Deserialize)]
struct ClaimResponse {
    #[serde(default)]
    native: bool,
    device_id: String,
    host_id: String,
    ssh_host: String,
    ssh_port: u16,
    ssh_username: String,
    ssh_host_fingerprint: String,
}

fn profile_dir(ssh_dir: &Path, profile: Option<&str>) -> anyhow::Result<PathBuf> {
    let Some(name) = profile else {
        return Ok(ssh_dir.to_owned());
    };
    anyhow::ensure!(
        name.len() <= 48
            && name.starts_with(|c: char| c.is_ascii_alphanumeric())
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')),
        "profile must start with a letter or digit and use 1-48 ASCII letters, digits, '-' or '_'"
    );
    let path = ssh_dir.join(format!("farpilot-machine-{}", name.to_ascii_lowercase()));
    anyhow::ensure!(!path.is_symlink(), "refusing a linked profile directory");
    fs::create_dir_all(&path)?;
    Ok(path)
}

pub async fn pair(code_or_url: &str, native: bool, profile: Option<&str>) -> anyhow::Result<()> {
    let claim_url = claim_url(code_or_url)?;
    let ssh_dir = home_dir()?.join(".ssh");
    fs::create_dir_all(&ssh_dir)?;
    let dir = profile_dir(&ssh_dir, profile)?;
    let key_path = dir.join(if native {
        "farpilot_native_ed25519"
    } else {
        "farpilot_ed25519"
    });
    ensure_key(&key_path)?;
    let public_key = fs::read_to_string(key_path.with_extension("pub"))?;
    let device_name = std::env::var("HOSTNAME")
        .or_else(|_| std::env::var("COMPUTERNAME"))
        .unwrap_or_else(|_| "FarPilot client".into());
    let mut payload = serde_json::json!({
        "device_name": device_name,
        "ssh_public_key": public_key,
    });
    if native {
        payload["native"] = true.into();
    }
    let response = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()?
        .post(claim_url)
        .json(&payload)
        .send()
        .await
        .map_err(reqwest::Error::without_url)?;
    if response.status() == reqwest::StatusCode::CONFLICT {
        anyhow::bail!("pairing mode mismatch or key already bound to another Host")
    }
    if !response.status().is_success() {
        anyhow::bail!("pairing failed with status {}", response.status());
    }
    let claim: ClaimResponse = response.json().await.map_err(reqwest::Error::without_url)?;
    anyhow::ensure!(native == claim.native, "unexpected pairing mode");
    anyhow::ensure!(
        claim
            .host_id
            .strip_prefix("host_")
            .is_some_and(|id| id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()))
            && claim.ssh_username == "farpilot"
            && !claim.ssh_host.starts_with('-')
            && !claim.ssh_host.is_empty()
            && claim
                .ssh_host
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-:".contains(&b)),
        "invalid Gateway SSH profile"
    );
    println!("Gateway: {}:{}", claim.ssh_host, claim.ssh_port);
    println!("SSH fingerprint: {}", claim.ssh_host_fingerprint);
    print!("Write the verified FarPilot SSH profile? [y/N] ");
    io::stdout().flush()?;
    let mut answer = String::new();
    io::stdin().read_line(&mut answer)?;
    if !matches!(answer.trim(), "y" | "Y" | "yes" | "YES") {
        anyhow::bail!("pairing succeeded but SSH profile was not written")
    }
    verify_and_store_host_key(&claim, &dir)?;
    write_ssh_profile(&claim, &key_path, &ssh_dir, &dir)?;
    if native {
        println!(
            "Add Machine: herdr machine add farpilot-native-{} --label {}",
            claim.host_id,
            profile.unwrap_or("DevBox")
        );
        return Ok(());
    }
    println!(
        "Paired device {}. Connect with: ssh farpilot-{}",
        claim.device_id, claim.host_id
    );
    Ok(())
}

fn claim_url(value: &str) -> anyhow::Result<Url> {
    if value.starts_with("https://") {
        let pairing = Url::parse(value)?;
        let secret = pairing
            .path_segments()
            .and_then(|mut segments| segments.next_back())
            .filter(|secret| !secret.is_empty())
            .ok_or_else(|| anyhow::anyhow!("pairing URL has no code"))?
            .to_owned();
        let mut claim = pairing;
        claim.set_path(&format!("/v1/pair/{secret}/claim"));
        claim.set_query(None);
        claim.set_fragment(None);
        return Ok(claim);
    }
    let base = std::env::var("FARPILOT_GATEWAY_URL")
        .map_err(|_| anyhow::anyhow!("set FARPILOT_GATEWAY_URL when using a short code"))?;
    let base = Url::parse(&base)?;
    if base.scheme() != "https" {
        anyhow::bail!("FARPILOT_GATEWAY_URL must use https")
    }
    Ok(base.join(&format!("v1/pair/{value}/claim"))?)
}

fn ensure_key(path: &Path) -> anyhow::Result<()> {
    if path.exists() && path.with_extension("pub").exists() {
        return Ok(());
    }
    let status = Command::new("ssh-keygen")
        .args(["-q", "-t", "ed25519", "-N", "", "-f"])
        .arg(path)
        .status()?;
    if !status.success() {
        anyhow::bail!("ssh-keygen failed")
    }
    Ok(())
}

fn known_hosts(claim: &ClaimResponse, ssh_dir: &Path) -> PathBuf {
    ssh_dir.join(if claim.native {
        "farpilot_native_known_hosts"
    } else {
        "farpilot_known_hosts"
    })
}

fn verify_and_store_host_key(claim: &ClaimResponse, ssh_dir: &Path) -> anyhow::Result<()> {
    let scan = Command::new("ssh-keyscan")
        .args(["-p", &claim.ssh_port.to_string(), &claim.ssh_host])
        .output()?;
    if !scan.status.success() || scan.stdout.is_empty() {
        anyhow::bail!("ssh-keyscan failed")
    }
    for line in std::str::from_utf8(&scan.stdout)?
        .lines()
        .filter(|line| !line.starts_with('#'))
    {
        let fingerprint = Command::new("ssh-keygen")
            .args(["-lf", "-"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn();
        let mut child = fingerprint?;
        writeln!(child.stdin.take().unwrap(), "{line}")?;
        let output = child.wait_with_output()?;
        let observed = String::from_utf8_lossy(&output.stdout);
        if output.status.success()
            && observed.split_whitespace().nth(1) == Some(claim.ssh_host_fingerprint.as_str())
        {
            fs::write(known_hosts(claim, ssh_dir), format!("{line}\n"))?;
            return Ok(());
        }
    }
    anyhow::bail!("Gateway SSH fingerprint does not match the pairing response")
}

fn write_ssh_profile(
    claim: &ClaimResponse,
    key_path: &Path,
    ssh_dir: &Path,
    dir: &Path,
) -> anyhow::Result<()> {
    let alias = if claim.native {
        format!("farpilot-native-{}", claim.host_id)
    } else {
        format!("farpilot-{}", claim.host_id)
    };
    let profile = format!(
        "Host {alias}\n  HostName {}\n  Port {}\n  User {}\n  IdentityFile {}\n  IdentitiesOnly yes\n  StrictHostKeyChecking yes\n  UserKnownHostsFile {}\n",
        claim.ssh_host,
        claim.ssh_port,
        claim.ssh_username,
        key_path.display(),
        known_hosts(claim, dir).display(),
    );
    let include_path = dir.join(if claim.native {
        "farpilot_native_config"
    } else {
        "farpilot_config"
    });
    fs::write(&include_path, profile)?;
    let main_config = ssh_dir.join("config");
    let include = format!("Include {}", include_path.display());
    let existing = match fs::read_to_string(&main_config) {
        Ok(value) => value,
        Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e.into()),
    };
    fs::write(main_config, config_with_global_include(&existing, &include))?;
    Ok(())
}

fn config_with_global_include(existing: &str, include: &str) -> String {
    let body = existing
        .lines()
        .filter(|line| line.trim() != include)
        .collect::<Vec<_>>()
        .join("\n");
    let body = body.trim_matches('\n');
    if body.is_empty() {
        format!("{include}\n")
    } else {
        format!("{include}\n\n{body}\n")
    }
}

fn home_dir() -> anyhow::Result<PathBuf> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| anyhow::anyhow!("HOME is not set"))
}

#[cfg(test)]
mod tests {
    use super::config_with_global_include;

    #[test]
    fn second_native_machine_keeps_legacy_profile_and_uses_distinct_files() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let mut claim = super::ClaimResponse {
            native: true,
            host_id: "host_a".into(),
            device_id: "device_a".into(),
            ssh_host: "gateway.example.com".into(),
            ssh_port: 22,
            ssh_username: "farpilot".into(),
            ssh_host_fingerprint: "SHA256:test".into(),
        };
        let legacy = super::profile_dir(root, None).unwrap();
        super::write_ssh_profile(
            &claim,
            &legacy.join("farpilot_native_ed25519"),
            root,
            &legacy,
        )
        .unwrap();
        let before = std::fs::read(root.join("farpilot_native_config")).unwrap();
        claim.host_id = "host_b".into();
        let second = super::profile_dir(root, Some("Work-2")).unwrap();
        for _ in 0..2 {
            super::write_ssh_profile(
                &claim,
                &second.join("farpilot_native_ed25519"),
                root,
                &second,
            )
            .unwrap();
        }
        assert_eq!(
            before,
            std::fs::read(root.join("farpilot_native_config")).unwrap()
        );
        let profile = std::fs::read_to_string(second.join("farpilot_native_config")).unwrap();
        assert!(profile.contains("Host farpilot-native-host_b\n"));
        assert!(profile.contains(&second.join("farpilot_native_ed25519").display().to_string()));
        assert!(
            profile.contains(
                &second
                    .join("farpilot_native_known_hosts")
                    .display()
                    .to_string()
            )
        );
        assert_eq!(
            std::fs::read_to_string(root.join("config"))
                .unwrap()
                .matches("Include ")
                .count(),
            2
        );
        for invalid in ["", "../escape", "-o", "other\nHost *", "path/sub"] {
            assert!(super::profile_dir(root, Some(invalid)).is_err());
        }
    }

    #[test]
    fn native_profile_preserves_terminal_identity_and_include() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let mut claim = super::ClaimResponse {
            native: false,
            host_id: "host_test".into(),
            device_id: "device_test".into(),
            ssh_host: "gateway.example.com".into(),
            ssh_username: "farpilot".into(),
            ssh_port: 22,
            ssh_host_fingerprint: "SHA256:test".into(),
        };
        super::write_ssh_profile(&claim, &home.join("terminal"), home, home).unwrap();
        let terminal = std::fs::read_to_string(home.join("farpilot_config")).unwrap();
        claim.native = true;
        super::write_ssh_profile(&claim, &home.join("native"), home, home).unwrap();
        assert_eq!(
            terminal,
            std::fs::read_to_string(home.join("farpilot_config")).unwrap()
        );
        let profile = std::fs::read_to_string(home.join("farpilot_native_config")).unwrap();
        assert!(profile.contains("Host farpilot-native-host_test\n"));
        assert!(profile.contains("farpilot_native_known_hosts"));
        assert_eq!(
            std::fs::read_to_string(home.join("config"))
                .unwrap()
                .matches("Include ")
                .count(),
            2
        );
    }

    #[test]
    fn farpilot_include_is_global_and_idempotent() {
        let include = "Include /home/example/.ssh/farpilot_config";
        let existing =
            "Host example\n  HostName example.com\nInclude /home/example/.ssh/farpilot_config\n";
        let updated = config_with_global_include(existing, include);
        assert!(updated.starts_with(&format!("{include}\n\nHost example")));
        assert_eq!(updated.matches(include).count(), 1);
        assert_eq!(config_with_global_include(&updated, include), updated);
    }
}
