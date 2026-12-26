use crate::error::DcsError;
use crate::vaicom::protocol::{MsgEntity, RadioEvent};
use crate::vaicom::VAICOM_EVENTS_PORT;
use tokio::net::UdpSocket;

pub struct EventEmitter {
    port: u16,
}

impl EventEmitter {
    pub fn new() -> Self {
        Self {
            port: VAICOM_EVENTS_PORT,
        }
    }

    pub fn with_port(port: u16) -> Self {
        Self { port }
    }

    pub async fn inject_event(&self, event: &RadioEvent) -> Result<(), DcsError> {
        let socket =
            UdpSocket::bind("127.0.0.1:0")
                .await
                .map_err(|source| DcsError::VaicomBind {
                    addr: "127.0.0.1:0".into(),
                    source,
                })?;
        let target = format!("127.0.0.1:{}", self.port);
        let json = serde_json::to_vec(event)?;
        socket
            .send_to(&json, &target)
            .await
            .map_err(|source| DcsError::VaicomSend { target, source })?;
        Ok(())
    }
}

impl Default for EventEmitter {
    fn default() -> Self {
        Self::new()
    }
}

pub fn inject_radio_message(
    eventid: u32,
    text: &str,
    sender_id: u64,
    receiver_id: u64,
) -> RadioEvent {
    RadioEvent {
        domsg: true,
        eventid,
        text: text.to_string(),
        sender: MsgEntity { id: sender_id },
        receiver: MsgEntity { id: receiver_id },
        eventkey: Some("wMsgLeaderCheckIn".to_string()),
        parameters: Some(serde_json::json!([true, 251.0])),
        speech: Some(
            serde_json::json!({"duration": 2.5, "files": ["msg_checkin.ogg"], "subtitle": "Check in"}),
        ),
        fsm: Some("playing".to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_event_emitter_json_format() {
        let event = inject_radio_message(4162, "Test Message", 123, 456);
        let json = serde_json::to_string(&event).unwrap();

        assert!(json.contains("\"domsg\":true"));
        assert!(json.contains("\"eventid\":4162"));
        assert!(json.contains("\"text\":\"Test Message\""));
        assert!(json.contains("\"pMsgSender\":{\"id_\":123}"));
        assert!(json.contains("\"pMsgReceiver\":{\"id_\":456}"));
        assert!(json.contains("\"eventkey\":\"wMsgLeaderCheckIn\""));
        assert!(json.contains("\"fsm\":\"playing\""));
    }

    #[tokio::test]
    async fn test_inject_event_sends_data() {
        let listener = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();

        let emitter = EventEmitter::with_port(port);
        let event = inject_radio_message(4162, "Test Message", 123, 456);

        emitter.inject_event(&event).await.unwrap();

        let mut buf = [0u8; 1024];
        let (len, _) = tokio::time::timeout(
            std::time::Duration::from_secs(1),
            listener.recv_from(&mut buf),
        )
        .await
        .expect("Timed out waiting for the injected radio event")
        .expect("Failed to receive the injected radio event");
        let received_json = std::str::from_utf8(&buf[..len]).unwrap();
        let received_event: RadioEvent = serde_json::from_str(received_json).unwrap();

        assert_eq!(received_event.eventid, 4162);
        assert_eq!(received_event.text, "Test Message");
        assert_eq!(received_event.sender.id, 123);
        assert_eq!(received_event.receiver.id, 456);
    }
}
