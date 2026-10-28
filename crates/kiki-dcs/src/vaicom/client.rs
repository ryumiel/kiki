use crate::error::DcsError;
use crate::vaicom::protocol::VaicomCommand;
use crate::vaicom::VAICOM_DEFAULT_PORT;
use tokio::net::UdpSocket;

pub struct VaicomClient {
    socket: UdpSocket,
    target: String,
}

impl VaicomClient {
    pub async fn new() -> Result<Self, DcsError> {
        Self::connect("0.0.0.0:0", ([127, 0, 0, 1], VAICOM_DEFAULT_PORT).into()).await
    }

    /// Connects to an explicit endpoint without falling back to production ports.
    /// Callers retain ownership of the listener while passing its bound address.
    pub async fn with_target(target: std::net::SocketAddr) -> Result<Self, DcsError> {
        if target.port() == 0 {
            return Err(DcsError::VaicomConnect {
                addr: target.to_string(),
                source: std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "destination port must be nonzero",
                ),
            });
        }
        let bind = if target.is_ipv4() {
            "127.0.0.1:0"
        } else {
            "[::1]:0"
        };
        Self::connect(bind, target).await
    }

    async fn connect(bind: &str, target: std::net::SocketAddr) -> Result<Self, DcsError> {
        let socket = UdpSocket::bind(bind)
            .await
            .map_err(|source| DcsError::VaicomBind {
                addr: bind.into(),
                source,
            })?;
        let target = target.to_string();
        socket
            .connect(&target)
            .await
            .map_err(|source| DcsError::VaicomConnect {
                addr: target.clone(),
                source,
            })?;
        Ok(Self { socket, target })
    }

    pub async fn send_command(&self, cmd: VaicomCommand) -> Result<(), DcsError> {
        let json = serde_json::to_vec(&cmd)?;
        self.socket
            .send(&json)
            .await
            .map_err(|source| DcsError::VaicomSend {
                target: self.target.clone(),
                source,
            })?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn send_aicomms(
        &self,
        command: u32,
        dcsid: String,
        reccat: String,
        selectunit: u64,
        selectrecipient: String,
        insert: bool,
        parameters: Vec<serde_json::Value>,
    ) -> Result<(), DcsError> {
        let cmd = VaicomCommand::AiComms {
            command,
            dcsid,
            reccat,
            selectunit,
            selectrecipient,
            insert,
            parameters,
            client: "KIKI".to_string(),
        };
        self.send_command(cmd).await
    }

    pub async fn send_device_control(
        &self,
        device: u32,
        command: u32,
        value: f64,
    ) -> Result<(), DcsError> {
        let cmd = VaicomCommand::DeviceControl {
            device: Some(device),
            command: Some(command),
            value: Some(value),
            extsequence: Vec::new(),
            devsequence: Vec::new(),
            client: "KIKI".to_string(),
        };
        self.send_command(cmd).await
    }

    pub async fn send_request_update(&self) -> Result<(), DcsError> {
        let cmd = VaicomCommand::RequestUpdate {
            client: "KIKI".to_string(),
            debug: false,
        };
        self.send_command(cmd).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn explicit_target_round_trip_and_invalid_target() {
        let listener = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let target = listener.local_addr().unwrap();
        let client = VaicomClient::with_target(target).await.unwrap();
        assert_eq!(client.socket.peer_addr().unwrap(), target);
        client.send_request_update().await.unwrap();
        let mut bytes = [0; 1024];
        let len =
            tokio::time::timeout(std::time::Duration::from_secs(2), listener.recv(&mut bytes))
                .await
                .unwrap()
                .unwrap();
        assert!(matches!(
            serde_json::from_slice::<VaicomCommand>(&bytes[..len]).unwrap(),
            VaicomCommand::RequestUpdate { .. }
        ));
        // Invalid configuration must fail before a socket can send to any fallback.
        assert!(VaicomClient::with_target("127.0.0.1:0".parse().unwrap())
            .await
            .is_err());
    }

    #[tokio::test]
    async fn test_client_command_serialization() {
        let listener = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let client_res = VaicomClient::with_target(listener.local_addr().unwrap()).await;
        assert!(client_res.is_ok());
        let _client = client_res.unwrap();

        let cmd = VaicomCommand::AiComms {
            command: 1,
            dcsid: "test".into(),
            reccat: "test".into(),
            selectunit: 0,
            selectrecipient: "test".into(),
            insert: false,
            parameters: vec![],
            client: "KIKI".into(),
        };
        let json = serde_json::to_string(&cmd).unwrap();
        assert!(json.contains("\"type\":\"mission.player.aicomms\""));
        assert!(json.contains("\"client\":\"KIKI\""));

        let cmd = VaicomCommand::RequestUpdate {
            client: "KIKI".into(),
            debug: false,
        };
        let json = serde_json::to_string(&cmd).unwrap();
        assert!(json.contains("\"type\":\"mission.player.requestupdate\""));
        assert!(json.contains("\"client\":\"KIKI\""));
    }
}
