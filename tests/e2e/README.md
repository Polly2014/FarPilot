# FarPilot end-to-end checks

`gateway-host.sh` runs the protocol, identity, enrollment, pairing, authorization, relay, backpressure, reconnect, Attach IPC, and fake-PTY suites as one deterministic regression gate.

The CI matrix adds two environment-specific checks that cannot be reproduced fully on macOS:

- `windows-latest` runs native DPAPI and ConPTY UTF-8/ANSI/resize validation.
- `ubuntu-latest` starts a disposable OpenSSH server and verifies forced-command and forwarding restrictions.

No test logs terminal payloads, private keys, real hostnames, public IPs, or raw production tokens.

## Herdr compatibility lab

[Herdr compatibility](../../.github/workflows/herdr-compat.yml) checks the official `herdrdev/herdr` stable releases. The admission version and protocol come from [FarPilot core](../../crates/farpilot-core/src/frame.rs). It does not change those constants, SSH request matching, installed software, device records or deployments.

- **Pull request:** changes to the lab or native compatibility contract exercise the pinned baseline. No issues are created.
- **Weekly:** Monday 03:17 UTC, after merge to the default branch. Skip the existing baseline and versions already reported by the Actions bot, including closed issues. Incomplete probes are retried on the next weekly run.
- **Manual:** choose **Actions → Herdr compatibility → Run workflow** on the default branch. Enter `latest` or a stable tag such as `v0.9.5`. Manual runs always retest and never create issues.

Each platform verifies the GitHub release asset SHA-256 before starting `herdr status client --json` with disposable user directories. The Windows probe extracts only `herdr.exe`; it does not test ConPTY. Reports include the protocol, generation, missing required capabilities and optional idle-timeout flag, not raw status JSON. Matching macOS clients also run both Native Machine labs below, including real loopback OpenSSH. No test connects to an existing Gateway.

Read the Actions summary or the `herdr-compatibility` artifact (`compatibility.md`, 30 days):

| Result | Meaning |
|---|---|
| `passed` | All three client probes meet the baseline and both Mac labs passed. This is not a Windows-to-Mac field test. |
| `unsupported` | Client capabilities match but the version is outside the strict pin. The native connection was not tested. |
| `incompatible` | A required client capability, generation or protocol differs. Optional idle timeout is not required. |
| `inconclusive` | Incomplete evidence or failed native lab. Inspect logs; do not infer an upstream regression. |

Only scheduled `unsupported` or `incompatible` results with complete probes can create a tracking issue. The write job has no upstream binaries or raw reports. Release lookup or integrity failures are workflow errors, not compatibility findings. GitHub asset digests are not independent vendor signatures.

## Native Machine lab

On macOS with Herdr TUI 0.9.5, Python 3 and `pyte` 0.8.2 on the Python import path, run the fast fixture from the repository root:

```sh
cargo test --locked -p farpilot-host --test native_machine official_machine_add_and_reconnect -- --ignored
```

The test creates two disposable homes and an empty Machine catalog. A test-only SSH stand-in recognizes fixed discovery operations and obtains platform and CLI metadata directly from the isolated peer. No SSH command string is evaluated. The lab exercises the private Gateway status socket once. Each native attachment then uses the Gateway library's own grant, readiness and connection-generation checks. The authenticated loopback WebSocket Host runs its normal `run_herdr` path with native support enabled, using the actual binary pipe implementation and official Herdr bridge. A local executable wrapper isolates the peer's home and rejects unexpected arguments. The production PTY factory, OpenSSH configuration and account permissions are not changed.

Both tests model Windows Herdr's optional `remote_bridge_idle_timeout=false` and check first-time `machine add`, both sidebar entries, UTF-8 input isolation, continuing output, unchanged terminal identity across three client disconnects, and switching back to Local. The stand-in also checks the Linux x86_64 discovery request. Neither test uses a model provider or production devices.

### Real OpenSSH comparison

Run as a regular macOS user with `/usr/bin/ssh`, `/usr/sbin/sshd` and `ssh-keygen`. Build the debug binary first:

```sh
cargo build --locked -p farpilot-cli
cargo test --locked -p farpilot-host --test native_machine openssh_machine_add_and_reopen -- --ignored --nocapture
```

This variant starts a short-lived, loopback-only `sshd` on a dynamic port. It authenticates the current unprivileged test user with a disposable key, pins the generated host key, disables forwarding and does not use the system SSH configuration. A private temporary directory in the user's home holds the test public key restrictions for `StrictModes`. No user SSH files are modified.

1. The stock `gateway attach` forced command rejects a non-PTY request; the real Herdr client cannot add the machine and the catalog remains empty.
2. The compiled `gateway native-ssh` forced command connects to the Gateway's private socket. A wrong Host and an unrelated request must fail. The real Herdr client must add the authorized machine and pass the common checks without touching the stand-in's listener.
3. After the client exits, the test produces a new marker on the peer. A fresh client has to restore its saved machine, see the marker, and deliver new input to that same terminal.

Both variants issue an authenticated native invitation without replacing the running Host and consume it in the test database. The OpenSSH variant uses the generated key restrictions with a disposable public key and temporary executable and socket paths. It tests the Rust discovery handler, private IPC, broker and Host. HTTP claims are tested separately. This does not test Windows, Linux account setup, TLS, Azure or off-machine discovery. When updating the pinned client version, verify the full requests for each supported operation and rerun both labs. Never relax matching to command substrings.
