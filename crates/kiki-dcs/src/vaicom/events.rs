use crate::error::DcsError;
use crate::vaicom::protocol::RadioEvent;
use tokio::net::UdpSocket;
use tokio::sync::mpsc::Sender;

use log::warn;

pub struct VaicomEventListener {
    port: u16,
    sender: Sender<RadioEvent>,
}

impl VaicomEventListener {
    pub fn new(port: u16, sender: Sender<RadioEvent>) -> Self {
        Self { port, sender }
    }

    pub async fn run(&self) -> Result<(), DcsError> {
        let addr = format!("0.0.0.0:{}", self.port);
        let socket = UdpSocket::bind(&addr)
            .await
            .map_err(|source| DcsError::VaicomBind {
                addr: addr.clone(),
                source,
            })?;

        let mut buf = [0u8; 65535];
        loop {
            let (len, _) =
                socket
                    .recv_from(&mut buf)
                    .await
                    .map_err(|source| DcsError::VaicomRecv {
                        bind_addr: addr.clone(),
                        source,
                    })?;
            if let Ok(event) = serde_json::from_slice::<RadioEvent>(&buf[..len]) {
                if event.domsg {
                    if let Err(e) = self.sender.send(event).await {
                        warn!("Failed to send VAICOM event: {}", e);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_event_conversion() {
        let event = RadioEvent {
            domsg: true,
            eventid: 4162,
            text: "Message text".to_string(),
            sender: crate::vaicom::protocol::MsgEntity { id: 123 },
            receiver: crate::vaicom::protocol::MsgEntity { id: 456 },
            eventkey: Some("wMsgTest".to_string()),
            parameters: None,
            speech: None,
            fsm: Some("playing".to_string()),
        };

        assert_eq!(event.text, "Message text");
        assert_eq!(event.sender.id, 123);
        assert_eq!(event.receiver.id, 456);
    }
}
