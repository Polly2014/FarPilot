# FarPilot

FarPilot connects SSH terminals and native Herdr Machines to enrolled outbound-only Windows Hosts through a self-hosted Linux Gateway.

## Project status

Follow the [stabilization roadmap](docs/roadmap.md) for current priorities and acceptance criteria. Update it when evidence changes; keep deployment details private.

The native Machine preview targets stable Herdr TUI 0.9.5 / protocol 22. See [README](README.md) for current workflows and [acceptance](tests/e2e/README.md) for test boundaries. The MVP design and Stage 0 results are historical, not proof of current release readiness. No signed stable release exists.

Preserve the terminal `gateway attach` and separate `gateway native-ssh` forced commands. A native invitation binds one dedicated key to one Host. Existing default profiles stay in place; additional ones use `pair --native --profile NAME`. Do not broaden exact discovery matches or run client scripts.

## Commands

Run commands from this directory unless a command supplies `--manifest-path`.

- `cargo fmt --all -- --check`
- `cargo clippy --workspace --all-targets --all-features -- -D warnings`
- `cargo test --workspace --locked --all-features` (or `cargo nextest run --workspace`)
- `cargo test --doc --workspace`
- `bash tests/workspace_layout.sh` and `bash tests/security/deployment_assets.sh`
- `bash tests/release/workflow_assets.sh` and `bash tests/release/signpath_application_workflow.sh`
- Windows CI builds both binaries and tests a real junction launch without enrollment. Exercise the opt-in Mac labs separately. Neither replaces real Windows sign-in and sleep testing.

## Architecture boundaries

- `farpilot-core` contains protocol and cryptographic types and has no network or database code.
- `farpilot-gateway` runs on Linux and owns SSH admission metadata, pairing, registry, and relay behavior.
- `farpilot-host` runs on native Windows and may launch only the configured Herdr executable.
- `farpilot-cli` contains command parsing and delegates behavior to library crates.
- `farpilot-host-runner` supervises the Windows child. Background native access requires explicit consent; managed upgrades must preserve the existing identity and rollback behavior.
- `deploy/gateway/install.ps1` is a preview template, assembled by `package-preview.ps1`. `deploy/windows/install.ps1` is the managed installer. Never serve the raw template or confuse unsigned CI assets with stable releases.

Keep units focused. Protocol rules belong in core, persistence belongs in Gateway, Windows terminal behavior belongs in Host, and CLI modules must not duplicate business logic.

## Security invariants

- The DevBox exposes no inbound listener.
- The Gateway SSH account never provides a general shell or port forwarding.
- QR codes never contain private keys or reusable bearer credentials.
- Terminal payloads, prompts, repository contents, and environment values are never logged.
- Unknown protocol versions, oversized frames, and unauthorized Host/device combinations fail closed.
- Do not add arbitrary remote command execution; the Host launches only Herdr.
- `gateway inventory` must stay local, read-only and free of key material. Keep actual site configuration and private audit reports outside Git. Distribution origins are not default Gateway addresses.
- Device authorization is deny-by-default and scoped to explicit Host grants.
- Host and device private keys remain on their originating devices.

## Development workflow

- Follow TDD: write a failing test, run it, implement the minimum behavior, and verify it passes.
- Run targeted tests before workspace-wide checks.
- Keep Windows-specific behavior behind testable interfaces so portable tests run on macOS/Linux.
- Never log or add test fixtures containing real credentials, hostnames, IP addresses, tokens, terminal content, or private data.
- Do not commit or push unless explicitly requested.
