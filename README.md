# FarPilot

> Pilot your agents from anywhere.

FarPilot securely connects standard SSH terminals to persistent Herdr sessions on outbound-only Windows hosts. A Linux Gateway accepts restricted SSH clients, while the Windows Host reaches it over outbound WSS 443 and exposes no inbound listener.

## Stage 0 status

The private Stage 0 deployment has passed its nine acceptance criteria on Windows, macOS, and iPhone. Protocol, Gateway, Host, pairing, revocation, restricted SSH attachment, deployment assets, and regression tests are implemented.

Stage 0.5 Window A also passed live CRT, desktop keyboard, natural token expiry, iPhone Safari, Moshi pairing/revocation/re-pair, existing Mac fallback, state-integrity, and log-redaction checks. The currently verified Windows operating mode is `farpilot host start` in a normal non-administrator PowerShell kept running and minimized. Unattended/background Host startup is not yet accepted, and Window B installer/rollback testing is deferred.

One-command installers and the verified release workflow are implemented on `main`, but the short installer endpoints and first stable GitHub Release are not live until a signed Release is published and the reviewed Nginx routes are deployed.

## Native Herdr Machine compatibility (experimental)

`farpilot host native-check` checks the configured local Herdr client and running server. Without a Host configuration, it looks for `herdr` on PATH and checks `default`. It prints capability flags only and exits nonzero if a requirement is missing. It never starts or upgrades Herdr. A successful check is not proof of SSH connectivity or a remote Machine setup.

The optional remote preflight is off by default. A Windows Host started with `FARPILOT_NATIVE_CHECK=1` advertises status support during the WebSocket upgrade. A Gateway operator with access to the **private local Gateway socket** can run `farpilot gateway native-check --device-id <device-id> --host-id <host-id>`. This is an operator diagnostic, not a public endpoint. The socket must remain owner-only: the caller supplies a device ID, not proof of device identity.

The Gateway checks the grant before and after each request, accepts one outstanding probe per Host connection and times it out after 12 seconds. The Host inspects only its configured Herdr session. The reply contains six booleans, never terminal output, paths or session names. The request cannot specify a command or executable. An old Host, a disabled check, a stripped upgrade header, or a failed check is not a positive result. Ordinary PTY attachment does not require a probe.

The experimental Host mode `FARPILOT_NATIVE_BRIDGE=1` includes readiness checks and additionally accepts a distinct native channel. Status-only mode does **not** enable it. The Gateway library checks the device grant, readiness and Host connection generation before opening the channel. The Host runs only its configured Herdr and session with `remote-client-bridge`, using binary pipes instead of ConPTY. Ordinary terminal requests still use ConPTY.

The experimental `gateway native-ssh` command is a separate non-PTY forced command. Its device and Host IDs must be fixed by the trusted SSH key binding, never by the SSH client. It accepts only exact Herdr 0.9.5 discovery and bridge requests, never executes shell input, and exposes the configured session as a single virtual `default` endpoint. It requires a compatible running stable 0.9.5 client/server pair (protocol 22); it cannot install, restart or upgrade Herdr. Unknown requests fail closed. Terminal keys and automatic enrollment still use `gateway attach` and do not enable native access.

For an approved test installation with matching Gateway and Host builds, use `farpilot host pair --native` to issue a five-minute, one-use invitation. Run the printed `farpilot pair --native` command on the Mac, verify the Gateway fingerprint independently, then use the printed `herdr machine add` command. Treat the invitation as a secret. Start the Host with native bridge support enabled before adding the Machine.

The first native Machine keeps its original key and SSH profile. For each additional Host append `--profile Work-2` (replace `Work-2` with a unique label) to the printed Mac pairing command. Each profile has its own SSH key, include and known-hosts file. Names are case-insensitive and use 1–48 ASCII letters, digits, `-` or `_`, starting with a letter or digit. Keep using the same profile for that Host. A key cannot switch modes or native Hosts. Existing terminal devices stay terminal-only. Revocation is rechecked on active native channels every two seconds. Back up the Gateway database before upgrading and do not use an older key writer against the upgraded database.

The [macOS integration lab](tests/e2e/README.md#real-openssh-comparison) exercises the compiled entry over real loopback OpenSSH. It is not Windows or Azure acceptance; no deployed SSH key bindings are changed.

## Architecture

```text
Mac OpenSSH / iPhone Moshi
            |
            v
   FarPilot Gateway on Linux
            ^
            | outbound WSS 443
            |
   FarPilot Host on Windows 11
            |
          Herdr
```

## One-command installation

### macOS or Linux CLI

Latest stable release:

```bash
curl -fsSL https://farpilot.polly.wang/install.sh | sh
```

Pinned version or deliberate downgrade:

```bash
curl -fsSL https://farpilot.polly.wang/install.sh \
  | sh -s -- --version v0.1.1
```

Preview without changing managed files:

```bash
curl -fsSL https://farpilot.polly.wang/install.sh \
  | sh -s -- --dry-run
```

The default destination is `~/.local/bin/farpilot`. Set `FARPILOT_INSTALL_DIR` to use another user-owned directory. The installer does not edit shell startup files; if needed, add:

```bash
export PATH="$HOME/.local/bin:$PATH"
```

### Windows Host

The hosted `/install.ps1` serves the **unsigned native preview**, not the stable installer. On Windows x64, keep Herdr 0.9.5 running and stop any earlier FarPilot Host before upgrading. In a normal non-administrator PowerShell session:

```powershell
irm https://farpilot.polly.wang/install.ps1 | iex
```

The download site is not a default Gateway. A fresh install verifies and places the CLI under `%LOCALAPPDATA%\FarPilot\preview` and exits without registering, pairing or starting a Host. Enrollment requires your own HTTPS Gateway and its invitation. An enrolled Host uses only the saved Gateway. Check the displayed Gateway before choosing:

- **Enter**: exit. **S**: foreground, no new invitation. **P**: issue a five-minute native pairing invitation and run in the foreground.
- **B**: explicitly install the verified CLI + runner ZIP, update user PATH and start the limited, current-user `FarPilot Host` sign-in task. This uses the managed installer's `-NativeBackground` mode and requires an existing registration. The installer waits for fresh online status and rolls back failed activation. It never starts Herdr itself. To stop and prevent login startup, run `Disable-ScheduledTask -TaskName 'FarPilot Host'` and `Stop-ScheduledTask -TaskName 'FarPilot Host'`.

The Host checks for a Gateway response every 30 seconds and retries a stalled connection using bounded backoff. To check managed status, use `farpilot host status`. A reachable Host still requires a running compatible Herdr session.

If background startup times out, keep the task result and the two status-file indicators from the error. Missing files mean no startup report was observed, not necessarily a network failure. The runner accepts the managed `bin` junction only when the resolved executables share a direct release directory under `%LOCALAPPDATA%\FarPilot\releases`. Use **S** for foreground operation while troubleshooting.

CI uses [package-preview.ps1](deploy/gateway/package-preview.ps1) to embed the managed installer and pin both SHA-256 values in the [hosted template](deploy/gateway/install.ps1). Serve only the generated script: the [HTTPS locations](deploy/gateway/windows-preview.nginx) expect `install.ps1` and `<commit>/{farpilot.exe,managed.zip}` under `/var/www/farpilot-preview`. For a pinned release, run the matching `install.ps1` from that release:

```powershell
.\install.ps1 -Version v0.1.1
```

Preview or skip startup-task creation:

```powershell
.\install.ps1 -DryRun
.\install.ps1 -NoStartupTask
```

Windows releases are installed under `%LOCALAPPDATA%\FarPilot\releases`; managed `current` and `bin` junctions activate a verified version without overwriting a running executable.

### Ubuntu Gateway

First install on supported Ubuntu:

```bash
curl -fsSL https://farpilot.polly.wang/install.sh \
  | sudo sh -s -- gateway --domain farpilot.example.com --email operator@example.com
```

Subsequent explicit upgrade:

```bash
curl -fsSL https://farpilot.polly.wang/install.sh \
  | sudo sh -s -- gateway
```

Gateway dry run:

```bash
curl -fsSL https://farpilot.polly.wang/install.sh \
  | sudo sh -s -- gateway --dry-run
```

Gateway mode supports Ubuntu 20.04, 22.04, and 24.04 on x86_64 or aarch64. It preserves the environment file, SQLite database, `authorized_keys`, SSH host keys, and certificates. Failed readiness checks restore the previous binary and configuration.

## Supported direct-install targets

| Role | Platforms |
|---|---|
| CLI | macOS Intel/Apple silicon; Linux x86_64/aarch64 |
| Host | Windows 11 x86_64; Windows ARM64 through x86_64 emulation |
| Gateway | Ubuntu 20.04/22.04/24.04 x86_64/aarch64 |

Updates are explicit and user-initiated. FarPilot does not perform background automatic updates.

## Verification and trust

Every direct installer requires the release manifest's SHA-256 digest and verifies the staged binary version before activation. Windows also enforces Authenticode policy when a signature is present. SHA-256 protects against corruption or a mismatched asset; it does not protect against simultaneous compromise of the release host and manifest.

Read [Installer security](docs/installer-security.md) for the trust boundary, rollback guarantees, and inspect-before-execute commands.

## Security and project policies

The SignPath Foundation application submitted on 2026-11-15 was not approved at this time because FarPilot does not yet show enough external public-trust and visibility signals. SignPath invited a future reapplication after broader community adoption and recognition. No certificate is active, and no signed stable Windows release has been published.

- [Code signing policy](docs/code-signing-policy.md)
- [Privacy policy](docs/privacy-policy.md)
- [Uninstall](docs/uninstall.md)
- [Security](SECURITY.md)
- [SignPath application readiness](docs/signpath-application.md)

Windows now provides transactional `-Uninstall` and confirmed `-PurgeState` modes. The uninstall guide documents conservative removal for every role.

FarPilot currently has one maintainer. Signing-related source, workflow, and release changes remain subject to automated security gates and explicit manual approval.

## Operations and design

- [Stage 0 runbook](docs/stage0-runbook.md)
- [Stage 0 acceptance](docs/stage0-acceptance.md)
- [Approved MVP specification](docs/specs/2026-11-11-farpilot-mvp-design.md)
- [One-command install design](docs/specs/2026-11-13-farpilot-one-command-install-design.md)
- [One-command install implementation plan](docs/plans/2026-11-13-farpilot-one-command-install-implementation.md)

## Security boundary

The DevBox exposes no inbound listener. The dedicated Gateway SSH account can attach an explicitly authorized device to Herdr, but cannot provide an arbitrary shell, forwarding, or remote command execution. Terminal contents, prompts, repository data, private keys, and pairing tokens are excluded from logs.

## License

Licensed under [Apache-2.0](LICENSE).
