use std::path::PathBuf;

use thiserror::Error;

#[derive(Clone, Debug)]
pub struct HerdrConfig {
    executable: PathBuf,
    session: Option<String>,
}

impl HerdrConfig {
    pub fn new(executable: PathBuf, session: Option<String>) -> Result<Self, HerdrConfigError> {
        if executable.as_os_str().is_empty() {
            return Err(HerdrConfigError::MissingExecutable);
        }
        if let Some(session) = &session {
            let valid = !session.is_empty()
                && session.len() <= 64
                && session
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'));
            if !valid {
                return Err(HerdrConfigError::InvalidSessionName);
            }
        }
        Ok(Self {
            executable,
            session,
        })
    }

    pub fn launch(&self, cols: u16, rows: u16) -> HerdrLaunch {
        HerdrLaunch {
            executable: self.executable.clone(),
            session: self.session.clone(),
            cols,
            rows,
        }
    }
}

#[derive(Clone, Debug)]
pub struct HerdrLaunch {
    executable: PathBuf,
    session: Option<String>,
    cols: u16,
    rows: u16,
}

impl HerdrLaunch {
    pub(crate) fn native_command(&self) -> tokio::process::Command {
        let mut command = tokio::process::Command::new(&self.executable);
        if let Some(session) = &self.session {
            command.args(["--session", session]);
        }
        for name in [
            "HERDR_SESSION",
            "HERDR_SOCKET_PATH",
            "HERDR_CLIENT_SOCKET_PATH",
            "HERDR_PANE_ID",
            "HERDR_ENV",
        ] {
            command.env_remove(name);
        }
        command
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true);
        command
    }

    pub fn executable(&self) -> &std::path::Path {
        &self.executable
    }

    pub fn session(&self) -> Option<&str> {
        self.session.as_deref()
    }

    pub fn cols(&self) -> u16 {
        self.cols
    }

    pub fn rows(&self) -> u16 {
        self.rows
    }
}

#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
pub enum HerdrConfigError {
    #[error("Herdr executable path is required")]
    MissingExecutable,
    #[error("Herdr session name contains unsupported characters")]
    InvalidSessionName,
}
