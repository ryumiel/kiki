use tokio::net::UdpSocket;
use tokio::sync::mpsc::Sender;
use crate::vaicom::protocol::RadioEvent;
use crate::dcs_lua::protocol::MessagePayload;

pub struct VaicomEventListener {
    port: u16,
    sender: Sender<MessagePayload>,
}

impl VaicomEventListener {
    pub fn new(port: u16, sender: Sender<MessagePayload>) -> Self {
        Self { port, sender }
    }

    pub async fn run(&self) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let addr = format!("0.0.0.0:{}", self.port);
        let socket = UdpSocket::bind(&addr).await?;
        
        let mut buf = [0u8; 65535];
        loop {
            let (len, _) = socket.recv_from(&mut buf).await?;
            if let Ok(event) = serde_json::from_slice::<RadioEvent>(&buf[..len]) {
                if event.domsg {
                    let payload = MessagePayload {
                        text: event.text,
                        sender: Some(event.sender.id.to_string()),
                        recipient: Some(event.receiver.id.to_string()),
                        timestamp: None,
                        message_type: Some("radio".to_string()),
                        frequency_hz: None,
                    };
                    if let Err(e) = self.sender.send(payload).await {
                        eprintln!("Failed to send VAICOM event: {}", e);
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
        };

        let payload = MessagePayload {
            text: event.text.clone(),
            sender: Some(event.sender.id.to_string()),
            recipient: Some(event.receiver.id.to_string()),
            timestamp: None,
            message_type: Some("radio".to_string()),
            frequency_hz: None,
        };

        assert_eq!(payload.text, "Message text");
        assert_eq!(payload.sender, Some("123".to_string()));
        assert_eq!(payload.recipient, Some("456".to_string()));
    }
}
