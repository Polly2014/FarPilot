mod device_cmd;
mod gateway_cmd;
mod host_cmd;
mod pair_cmd;
#[cfg(windows)]
mod qr;

use std::path::PathBuf;

use clap::{Parser, Subcommand};
use url::Url;

#[derive(Debug, Parser)]
#[command(
    name = "farpilot",
    version,
    about = "Pilot persistent agents from anywhere"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Configure and run the outbound Windows Host.
    Host {
        #[command(subcommand)]
        command: HostCommand,
    },
    /// Operate the Linux Gateway.
    Gateway {
        #[command(subcommand)]
        command: GatewayCommand,
    },
    /// Pair this client using a short code or pairing URL.
    Pair {
        code_or_url: String,
        #[arg(long)]
        native: bool,
        /// Isolate a second native Machine's key, SSH profile and Herdr label.
        #[arg(long, requires = "native")]
        profile: Option<String>,
    },
    /// List paired client devices.
    Devices,
    /// Revoke one paired client device.
    Revoke {
        device_id: String,
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Debug, Subcommand)]
enum HostCommand {
    /// Enroll this machine and create its local Host configuration.
    Setup {
        #[arg(long, value_parser = parse_https_url)]
        gateway: Url,
        #[arg(
            long,
            required_unless_present = "enrollment_code_stdin",
            conflicts_with = "enrollment_code_stdin"
        )]
        enrollment_code: Option<String>,
        /// Read a single invitation from stdin instead of including it in process arguments.
        #[arg(long)]
        enrollment_code_stdin: bool,
        /// Register only; request a native invitation separately.
        #[arg(long)]
        native: bool,
        #[arg(long)]
        name: String,
    },
    /// Start the outbound Host connection loop.
    Start,
    /// Inspect the configured local Herdr session without starting or updating it.
    NativeCheck,
    /// Internal runner-managed Host connection loop.
    #[command(hide = true)]
    RunManaged {
        #[arg(long)]
        status_file: PathBuf,
        #[arg(long)]
        event_log: PathBuf,
    },
    /// Create a new five-minute client pairing invitation.
    Pair {
        #[arg(long)]
        native: bool,
    },
    /// Show local Host and Gateway connection status.
    Status {
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Subcommand)]
enum GatewayCommand {
    /// List active Hosts, client devices and grants from the local Gateway database.
    Inventory {
        #[arg(long)]
        json: bool,
    },
    /// Restricted non-PTY SSH entry for one device and one Host.
    #[cfg(unix)]
    NativeSsh {
        #[arg(long)]
        device_id: String,
        #[arg(long)]
        host_id: String,
        #[arg(long, default_value = "/run/farpilot/gateway.sock")]
        socket: PathBuf,
    },
    /// Query an authorized Host's native readiness over the private Gateway socket.
    #[cfg(unix)]
    NativeCheck {
        #[arg(long)]
        device_id: String,
        #[arg(long)]
        host_id: String,
        #[arg(
            long,
            env = "FARPILOT_GATEWAY_SOCKET",
            default_value = "/run/farpilot/gateway.sock"
        )]
        socket: PathBuf,
    },
    /// Start HTTP/WSS and local Attach services.
    Serve {
        #[arg(long, default_value = "127.0.0.1:8787")]
        bind: String,
        #[arg(
            long,
            env = "FARPILOT_DATABASE_URL",
            default_value = "sqlite://farpilot.db"
        )]
        database_url: String,
        #[arg(
            long,
            env = "FARPILOT_GATEWAY_SOCKET",
            default_value = "/run/farpilot/gateway.sock"
        )]
        socket: PathBuf,
    },
    /// Manage one-time Host enrollment codes.
    Enrollment {
        #[command(subcommand)]
        command: EnrollmentCommand,
    },
    /// Attach an authorized SSH device to its FarPilot Host.
    Attach {
        #[arg(long)]
        device_id: String,
        #[arg(
            long,
            env = "FARPILOT_GATEWAY_SOCKET",
            default_value = "/run/farpilot/gateway.sock"
        )]
        socket: PathBuf,
    },
}

#[derive(Debug, Subcommand)]
enum EnrollmentCommand {
    /// Create a short-lived Host enrollment code.
    Create,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    match Cli::parse().command {
        Command::Host {
            command:
                HostCommand::Setup {
                    gateway,
                    enrollment_code,
                    enrollment_code_stdin,
                    native,
                    name,
                },
        } => {
            let code = if enrollment_code_stdin {
                let mut line = String::new();
                std::io::stdin().read_line(&mut line)?;
                line
            } else {
                enrollment_code.ok_or_else(|| anyhow::anyhow!("missing enrollment code"))?
            };
            anyhow::ensure!(!code.trim().is_empty(), "empty enrollment code");
            host_cmd::setup(gateway, code.trim(), &name, native).await
        }
        Command::Host {
            command: HostCommand::Start,
        } => host_cmd::start().await,
        Command::Host {
            command: HostCommand::NativeCheck,
        } => host_cmd::native_check().await,
        Command::Host {
            command:
                HostCommand::RunManaged {
                    status_file,
                    event_log,
                },
        } => host_cmd::run_managed(status_file, event_log).await,
        Command::Host {
            command: HostCommand::Pair { native },
        } => host_cmd::pair(native).await,
        Command::Host {
            command: HostCommand::Status { json },
        } => host_cmd::status(json),
        #[cfg(unix)]
        Command::Gateway {
            command:
                GatewayCommand::NativeSsh {
                    device_id,
                    host_id,
                    socket,
                },
        } => farpilot_gateway::native_ssh::run(device_id, host_id, &socket).await,
        #[cfg(unix)]
        Command::Gateway {
            command:
                GatewayCommand::NativeCheck {
                    device_id,
                    host_id,
                    socket,
                },
        } => gateway_cmd::native_check(device_id, host_id, &socket).await,
        Command::Gateway {
            command: GatewayCommand::Inventory { json },
        } => device_cmd::inventory(json).await,
        Command::Gateway {
            command: GatewayCommand::Attach { device_id, socket },
        } => gateway_cmd::run_attach(&device_id, &socket).await,
        Command::Gateway {
            command:
                GatewayCommand::Serve {
                    bind,
                    database_url,
                    socket,
                },
        } => gateway_cmd::run_serve(&bind, &database_url, &socket).await,
        Command::Gateway {
            command:
                GatewayCommand::Enrollment {
                    command: EnrollmentCommand::Create,
                },
        } => {
            let database_url = std::env::var("FARPILOT_DATABASE_URL")
                .unwrap_or_else(|_| "sqlite://farpilot.db".into());
            println!("{}", gateway_cmd::create_enrollment(&database_url).await?);
            Ok(())
        }
        Command::Pair {
            code_or_url,
            native,
            profile,
        } => pair_cmd::pair(&code_or_url, native, profile.as_deref()).await,
        Command::Devices => device_cmd::list().await,
        Command::Revoke { device_id, yes } => device_cmd::revoke(&device_id, yes).await,
    }
}

fn parse_https_url(value: &str) -> Result<Url, String> {
    let url = Url::parse(value).map_err(|error| error.to_string())?;
    if url.scheme() != "https" || url.host_str().is_none() {
        return Err("Gateway URL must use https://".into());
    }
    if !url.username().is_empty()
        || url.password().is_some()
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(
            "Gateway URL must be an HTTPS origin without credentials, path, query or fragment"
                .into(),
        );
    }
    Ok(url)
}
