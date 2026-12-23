//! SSH tunnels: PostgreSQL behind a server that only SSH can reach.
//!
//! [`open`] signs in to the SSH server, then listens on a free port on
//! 127.0.0.1. Every connection made to that port is carried to the database
//! through its own `direct-tcpip` channel, so the pool connects to the local
//! port as if the database were there.
//!
//! The server's host key is checked against `known_hosts` first. A key that
//! isn't there stops the connection with [`SshError::UnknownHost`], which
//! carries its fingerprint, so the person can be asked; connecting again with
//! that fingerprint in [`SshConfig::trust`] records it and goes on. A key that
//! differs from the one recorded always stops it.

use std::fmt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use russh::client::{self, Handle};
use russh::keys::PublicKeyOrCertificate;
use russh::keys::{self, HashAlg, PrivateKeyWithHashAlg, PublicKey};
use tokio::net::TcpListener;

/// How the SSH user signs in.
#[derive(Clone, PartialEq, Eq)]
pub enum SshAuth {
    Password(String),
    /// A private key file, with its passphrase when it has one.
    Key {
        path: PathBuf,
        passphrase: Option<String>,
    },
}

/// Where the SSH server is and who signs in to it.
#[derive(Clone, PartialEq, Eq)]
pub struct SshConfig {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub auth: SshAuth,
    /// The `known_hosts` file; `None` is `~/.ssh/known_hosts`.
    pub known_hosts: Option<PathBuf>,
    /// The fingerprint (`SHA256:…`) of an unknown host key the person has
    /// agreed to trust. It is recorded in `known_hosts` when it is seen.
    pub trust: Option<String>,
}

impl fmt::Debug for SshConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let auth = match &self.auth {
            SshAuth::Password(_) => "password <redacted>".to_string(),
            SshAuth::Key { path, .. } => format!("key {}", path.display()),
        };
        f.debug_struct("SshConfig")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("user", &self.user)
            .field("auth", &auth)
            .field("known_hosts", &self.known_hosts)
            .field("trust", &self.trust)
            .finish()
    }
}

/// Why the tunnel couldn't be opened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SshError {
    /// The SSH server's key isn't in `known_hosts` yet.
    UnknownHost {
        host: String,
        port: u16,
        fingerprint: String,
    },
    /// The key differs from the one `known_hosts` records for this host.
    HostKeyChanged {
        host: String,
        line: usize,
    },
    Authentication(String),
    Key(String),
    Unreachable(String),
    Failed(String),
}

impl fmt::Display for SshError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownHost {
                host, fingerprint, ..
            } => write!(
                f,
                "The SSH server {host} isn't known yet. Its key's fingerprint is {fingerprint}."
            ),
            Self::HostKeyChanged { host, line } => write!(
                f,
                "The SSH server {host} sent a different key from the one known_hosts \
                 records (line {line}). Someone may be intercepting the connection; \
                 if the server's key really changed, remove that line first."
            ),
            Self::Authentication(user) => {
                write!(
                    f,
                    "The SSH server didn't accept these credentials for {user}."
                )
            }
            Self::Key(detail) => write!(f, "Couldn't read the SSH key: {detail}"),
            Self::Unreachable(detail) => write!(f, "Couldn't reach the SSH server: {detail}"),
            Self::Failed(detail) => write!(f, "The SSH connection failed: {detail}"),
        }
    }
}

impl std::error::Error for SshError {}

/// A running tunnel. Dropping it stops listening and closes the SSH session.
pub struct Tunnel {
    local_port: u16,
    task: tokio::task::JoinHandle<()>,
}

impl Tunnel {
    /// The port on 127.0.0.1 that leads to the database.
    pub fn local_port(&self) -> u16 {
        self.local_port
    }
}

impl Drop for Tunnel {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// `SHA256:…`, as `ssh` prints it.
pub fn fingerprint(key: &PublicKey) -> String {
    key.fingerprint(HashAlg::Sha256).to_string()
}

/// Checks the server's key against `known_hosts` while signing in.
struct Checker {
    host: String,
    port: u16,
    known_hosts: Option<PathBuf>,
    trust: Option<String>,
    /// Why the key was refused, read after the handshake fails.
    refused: Arc<Mutex<Option<SshError>>>,
}

impl Checker {
    fn check(&self, key: &PublicKey) -> Result<bool, SshError> {
        let known = match &self.known_hosts {
            Some(path) => keys::check_known_hosts_path(&self.host, self.port, key, path),
            None => keys::check_known_hosts(&self.host, self.port, key),
        };
        match known {
            Ok(true) => return Ok(true),
            Err(keys::Error::KeyChanged { line }) => {
                return Err(SshError::HostKeyChanged {
                    host: self.host.clone(),
                    line,
                })
            }
            // No file yet, or the host isn't in it: unknown.
            Ok(false) | Err(_) => {}
        }
        let fingerprint = fingerprint(key);
        if self.trust.as_deref() != Some(fingerprint.as_str()) {
            return Err(SshError::UnknownHost {
                host: self.host.clone(),
                port: self.port,
                fingerprint,
            });
        }
        let learned = match &self.known_hosts {
            Some(path) => {
                keys::known_hosts::learn_known_hosts_path(&self.host, self.port, key, path)
            }
            None => keys::known_hosts::learn_known_hosts(&self.host, self.port, key),
        };
        learned.map_err(|error| {
            SshError::Failed(format!(
                "couldn't record the host key in known_hosts: {error}"
            ))
        })?;
        Ok(true)
    }
}

impl client::Handler for Checker {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        server_key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let PublicKeyOrCertificate::PublicKey { key, .. } = server_key else {
            *self.refused.lock().unwrap() = Some(SshError::Failed(
                "the server offered a host certificate, which isn't supported".into(),
            ));
            return Ok(false);
        };
        match self.check(key) {
            Ok(accepted) => Ok(accepted),
            Err(error) => {
                *self.refused.lock().unwrap() = Some(error);
                Ok(false)
            }
        }
    }
}

/// Signs in to `ssh` and forwards a local port to `to_host:to_port`, as the
/// SSH server sees it (often `127.0.0.1` and the database's port).
pub async fn open(
    ssh: &SshConfig,
    to_host: &str,
    to_port: u16,
    timeout: Duration,
) -> Result<Tunnel, SshError> {
    let refused = Arc::new(Mutex::new(None));
    let checker = Checker {
        host: ssh.host.clone(),
        port: ssh.port,
        known_hosts: ssh.known_hosts.clone(),
        trust: ssh.trust.clone(),
        refused: refused.clone(),
    };
    let config = Arc::new(client::Config {
        keepalive_interval: Some(Duration::from_secs(30)),
        ..Default::default()
    });
    let connecting = client::connect(config, (ssh.host.as_str(), ssh.port), checker);
    let mut handle = match tokio::time::timeout(timeout, connecting).await {
        Err(_) => {
            return Err(SshError::Unreachable(format!(
                "no answer within {} seconds",
                timeout.as_secs()
            )))
        }
        Ok(Err(error)) => {
            return Err(refused
                .lock()
                .unwrap()
                .take()
                .unwrap_or_else(|| match error {
                    russh::Error::IO(error) => SshError::Unreachable(error.to_string()),
                    other => SshError::Failed(other.to_string()),
                }))
        }
        Ok(Ok(handle)) => handle,
    };

    sign_in(&mut handle, ssh).await?;

    let listener = TcpListener::bind(("127.0.0.1", 0))
        .await
        .map_err(|error| SshError::Failed(format!("couldn't listen locally: {error}")))?;
    let local_port = listener
        .local_addr()
        .map_err(|error| SshError::Failed(error.to_string()))?
        .port();
    let handle = Arc::new(handle);
    let to_host = to_host.to_string();
    let task = tokio::spawn(async move {
        while let Ok((mut socket, from)) = listener.accept().await {
            let handle = handle.clone();
            let to_host = to_host.clone();
            tokio::spawn(async move {
                let channel = handle
                    .channel_open_direct_tcpip(
                        to_host,
                        u32::from(to_port),
                        from.ip().to_string(),
                        u32::from(from.port()),
                    )
                    .await;
                // A channel the server refuses closes this socket; the pool
                // reports that as a failed connection.
                if let Ok(channel) = channel {
                    let mut stream = channel.into_stream();
                    let _ = tokio::io::copy_bidirectional(&mut socket, &mut stream).await;
                }
            });
        }
    });
    Ok(Tunnel { local_port, task })
}

async fn sign_in(handle: &mut Handle<Checker>, ssh: &SshConfig) -> Result<(), SshError> {
    let failed = |error: russh::Error| SshError::Failed(error.to_string());
    let result = match &ssh.auth {
        SshAuth::Password(password) => handle
            .authenticate_password(&ssh.user, password)
            .await
            .map_err(failed)?,
        SshAuth::Key { path, passphrase } => {
            let key = keys::load_secret_key(path, passphrase.as_deref())
                .map_err(|error| SshError::Key(error.to_string()))?;
            let hash = handle
                .best_supported_rsa_hash()
                .await
                .map_err(failed)?
                .flatten();
            handle
                .authenticate_publickey(&ssh.user, PrivateKeyWithHashAlg::new(Arc::new(key), hash))
                .await
                .map_err(failed)?
        }
    };
    if result.success() {
        Ok(())
    } else {
        Err(SshError::Authentication(ssh.user.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_output_hides_the_password() {
        let config = SshConfig {
            host: "bastion".into(),
            port: 22,
            user: "ada".into(),
            auth: SshAuth::Password("hunter2".into()),
            known_hosts: None,
            trust: None,
        };
        let text = format!("{config:?}");
        assert!(!text.contains("hunter2"), "{text}");
        assert!(text.contains("redacted"));
    }

    #[test]
    fn an_unknown_host_names_its_fingerprint() {
        let error = SshError::UnknownHost {
            host: "bastion".into(),
            port: 22,
            fingerprint: "SHA256:abc".into(),
        };
        assert!(error.to_string().contains("SHA256:abc"));
    }
}
