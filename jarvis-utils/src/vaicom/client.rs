use tokio::net::UdpSocket;
use crate::vaicom::protocol::VaicomCommand;
use crate::vaicom::VAICOM_DEFAULT_PORT;

pub struct VaicomClient {
    socket: UdpSocket,
}

impl VaicomClient {
    pub async fn new() -> Result<Self, Box<dyn std::error::Error>> {
        let socket = UdpSocket::bind("0.0.0.0:0").await?;
        socket.connect(format!("127.0.0.1:{}", VAICOM_DEFAULT_PORT)).await?;
        Ok(Self { socket })
    }

    pub async fn send_command(&self, cmd: VaicomCommand) -> Result<(), Box<dyn std::error::Error>> {
        let json = serde_json::to_vec(&cmd)?;
        self.socket.send(&json).await?;
        Ok(())
    }

    pub async fn send_aicomms(
        &self,
        command: u32,
        dcsid: String,
        reccat: String,
        selectunit: u64,
        selectrecipient: String,
        insert: bool,
        parameters: Vec<serde_json::Value>,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let cmd = VaicomCommand::AiComms {
            command,
            dcsid,
            reccat,
            selectunit,
            selectrecipient,
            insert,
            parameters,
            client: "JARVIS".to_string(),
        };
        self.send_command(cmd).await
    }

    pub async fn send_request_update(&self) -> Result<(), Box<dyn std::error::Error>> {
        let cmd = VaicomCommand::RequestUpdate {
            client: "JARVIS".to_string(),
        };
        self.send_command(cmd).await
    }
}
