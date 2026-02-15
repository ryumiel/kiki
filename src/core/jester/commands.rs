use tokio::sync::mpsc;
use uuid::Uuid;

use crate::dcs_lua::{DcsCommand, DcsResponse, JesterCommandPayload};

use super::intents::{find_intent, JesterIntent};

#[derive(Debug)]
pub enum JesterError {
    IntentNotFound(String),
    ExecutionFailed(String),
    ChannelClosed,
}

impl std::fmt::Display for JesterError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            JesterError::IntentNotFound(id) => write!(f, "Jester intent not found: {}", id),
            JesterError::ExecutionFailed(msg) => write!(f, "Jester execution failed: {}", msg),
            JesterError::ChannelClosed => write!(f, "DCS Lua channel closed"),
        }
    }
}

impl std::error::Error for JesterError {}

pub struct JesterController {
    command_tx: mpsc::Sender<DcsCommand>,
}

impl JesterController {
    pub fn new(command_tx: mpsc::Sender<DcsCommand>) -> Self {
        Self { command_tx }
    }

    pub async fn execute_intent(&self, intent_id: &str) -> Result<(), JesterError> {
        let intent = super::intents::JESTER_INTENTS
            .iter()
            .find(|i| i.id == intent_id)
            .ok_or_else(|| JesterError::IntentNotFound(intent_id.to_string()))?;

        self.execute_sequence(intent.sequence, Some(intent_id))
            .await
    }

    pub async fn execute_from_transcript(
        &self,
        transcript: &str,
    ) -> Result<&'static JesterIntent, JesterError> {
        let intent = find_intent(transcript)
            .ok_or_else(|| JesterError::IntentNotFound(transcript.to_string()))?;

        self.execute_sequence(intent.sequence, Some(intent.id))
            .await?;

        Ok(intent)
    }

    pub async fn execute_sequence(
        &self,
        sequence: &[u8],
        intent_id: Option<&str>,
    ) -> Result<(), JesterError> {
        let command = DcsCommand::JesterCommand {
            id: Uuid::new_v4().to_string(),
            payload: JesterCommandPayload {
                sequence: sequence.to_vec(),
                intent_id: intent_id.map(|s| s.to_string()),
            },
        };

        self.command_tx
            .send(command)
            .await
            .map_err(|_| JesterError::ChannelClosed)?;

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn execute_intent_sends_command() {
        let (tx, mut rx) = mpsc::channel(16);
        let controller = JesterController::new(tx);

        controller
            .execute_intent("JESTER.RADAR_TWS_AUTO")
            .await
            .unwrap();

        let cmd = rx.recv().await.unwrap();
        match cmd {
            DcsCommand::JesterCommand { payload, .. } => {
                assert_eq!(payload.sequence, vec![1, 1]);
                assert_eq!(payload.intent_id.as_deref(), Some("JESTER.RADAR_TWS_AUTO"));
            }
            _ => panic!("Expected JesterCommand"),
        }
    }

    #[tokio::test]
    async fn execute_from_transcript_finds_intent() {
        let (tx, mut rx) = mpsc::channel(16);
        let controller = JesterController::new(tx);

        let intent = controller
            .execute_from_transcript("Jester, select Phoenix")
            .await
            .unwrap();

        assert_eq!(intent.id, "JESTER.WEAPON_PHOENIX");
        assert_eq!(intent.voice_feedback, "Jester: Phoenix selected");

        let cmd = rx.recv().await.unwrap();
        match cmd {
            DcsCommand::JesterCommand { payload, .. } => {
                assert_eq!(payload.sequence, vec![2, 1]);
            }
            _ => panic!("Expected JesterCommand"),
        }
    }

    #[tokio::test]
    async fn unknown_intent_returns_error() {
        let (tx, _rx) = mpsc::channel(16);
        let controller = JesterController::new(tx);

        let result = controller.execute_intent("JESTER.UNKNOWN").await;
        assert!(matches!(result, Err(JesterError::IntentNotFound(_))));
    }
}
