use crate::error::DcsError;
use crate::vaicom::protocol::VaicomCommand;
use crate::vaicom::VAICOM_DEFAULT_PORT;
use std::sync::{Arc, Mutex};
use tokio::net::UdpSocket;
use tokio::sync::Notify;
use tokio::task::JoinHandle;

/// Captures incoming VAICOM commands for testing and verification.
pub struct CommandReceiver {
    commands: Arc<Mutex<Vec<VaicomCommand>>>,
    handle: Option<JoinHandle<()>>,
    shutdown_notify: Arc<Notify>,
    port: u16,
}

impl CommandReceiver {
    /// Starts the command receiver on 127.0.0.1:33491.
    pub async fn start() -> Result<Self, DcsError> {
        Self::start_on_port(VAICOM_DEFAULT_PORT).await
    }

    /// Starts the command receiver on a specific port. Use port 0 for ephemeral port.
    pub async fn start_on_port(port: u16) -> Result<Self, DcsError> {
        let commands = Arc::new(Mutex::new(Vec::new()));
        let shutdown_notify = Arc::new(Notify::new());

        let addr = format!("127.0.0.1:{}", port);
        let socket = UdpSocket::bind(&addr)
            .await
            .map_err(|source| DcsError::VaicomBind {
                addr: addr.clone(),
                source,
            })?;
        let actual_port = socket
            .local_addr()
            .map_err(|source| DcsError::VaicomBind { addr, source })?
            .port();

        let cmds = Arc::clone(&commands);
        let shutdown = Arc::clone(&shutdown_notify);

        let handle = tokio::spawn(async move {
            let mut buf = [0u8; 8192];
            loop {
                tokio::select! {
                    result = socket.recv_from(&mut buf) => {
                        match result {
                            Ok((len, _)) => {
                                let data = &buf[..len];
                                if let Ok(cmd) = serde_json::from_slice::<VaicomCommand>(data) {
                                    let mut cmds_lock = cmds.lock().unwrap();
                                    cmds_lock.push(cmd);
                                }
                            }
                            Err(_) => {
                                break;
                            }
                        }
                    }
                    _ = shutdown.notified() => {
                        break;
                    }
                }
            }
        });

        Ok(Self {
            commands,
            handle: Some(handle),
            shutdown_notify,
            port: actual_port,
        })
    }

    /// Cancels and joins the receiver, releasing its socket before returning.
    pub async fn shutdown(&mut self) {
        if let Some(handle) = self.handle.as_mut() {
            handle.abort();
            let result = handle.await;
            if let Err(error) = result {
                assert!(error.is_cancelled(), "command receiver failed: {error}");
            }
        }
        self.handle = None;
    }

    /// Returns the port the receiver is listening on.
    pub fn port(&self) -> u16 {
        self.port
    }

    /// Returns all captured commands.
    pub fn received_commands(&self) -> Vec<VaicomCommand> {
        self.commands.lock().unwrap().clone()
    }
}

impl Drop for CommandReceiver {
    fn drop(&mut self) {
        self.shutdown_notify.notify_waiters();
        if let Some(handle) = self.handle.take() {
            handle.abort();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tokio::net::UdpSocket;

    #[tokio::test]
    async fn test_command_receiver_captures_commands() {
        let mut receiver = CommandReceiver::start_on_port(0)
            .await
            .expect("Failed to start receiver");
        let port = receiver.port();

        let sender_socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let target = format!("127.0.0.1:{}", port);

        let cmd = VaicomCommand::RequestUpdate {
            client: "TEST_CLIENT".to_string(),
            debug: false,
        };
        let json = serde_json::to_vec(&cmd).unwrap();

        sender_socket.send_to(&json, &target).await.unwrap();

        let mut attempts = 0;
        while receiver.received_commands().is_empty() && attempts < 10 {
            tokio::time::sleep(Duration::from_millis(50)).await;
            attempts += 1;
        }

        receiver.shutdown().await;
        let received = receiver.received_commands();
        assert!(!received.is_empty(), "No commands received after 500ms");

        match &received[0] {
            VaicomCommand::RequestUpdate { client, .. } => {
                assert_eq!(client, "TEST_CLIENT");
            }
            _ => panic!("Expected RequestUpdate command"),
        }
    }
}
