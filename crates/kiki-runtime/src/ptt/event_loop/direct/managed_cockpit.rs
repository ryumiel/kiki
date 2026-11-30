use super::super::local_start::EndRecognition;
use super::{
    DirectEdge, Epochs, LocalCapture, LocalStartRecognizer, Packet, Peer, Press,
    PttEventLoopContext, PttHandler, TaggedCapture, MAX_UTTERANCE_SAMPLES,
};
use std::{collections::VecDeque, future::Future, pin::Pin};
use tokio::time::Instant;

pub(super) struct ManagedTurn {
    // One logical press owns the Rio utterance. Matching physical presses
    // share it during pending admission, while each span is classified locally.
    press: Press,
    epochs: Vec<u64>,
    pending: VecDeque<LocalCapture>,
    captured_samples: usize,
    offered: bool,
    open: bool,
}

pub(super) struct ClassifiedSpan {
    first_epoch: u64,
    generation: u64,
    epoch: u64,
    pcm: Vec<i16>,
    classification: EndRecognition,
}

pub(super) type ManagedRecognition = Pin<Box<dyn Future<Output = ClassifiedSpan> + Send>>;

impl ManagedTurn {
    pub(super) fn release(&mut self, epoch: u64) {
        if let Some(capture) = self
            .pending
            .iter_mut()
            .find(|capture| capture.tagged.epoch == epoch)
        {
            capture.tagged.released = Some(Instant::now());
        }
    }

    pub(super) fn accepts_packet(&self, packet: &Packet) -> bool {
        self.pending
            .iter()
            .any(|capture| packet.epoch() == Some(capture.tagged.epoch))
    }

    pub(super) fn packet(
        &mut self,
        packet: Packet,
        format: Option<(u64, u32, u16)>,
        epochs: &Epochs,
    ) {
        if let Some(capture) = self
            .pending
            .iter_mut()
            .find(|capture| packet.epoch() == Some(capture.tagged.epoch))
        {
            let before = capture.pcm.len();
            let valid = capture.consume(packet, format);
            self.captured_samples += capture.pcm.len() - before;
            if !valid || self.captured_samples > MAX_UTTERANCE_SAMPLES {
                epochs.publish_retirement(capture.tagged.epoch);
            }
        }
    }
}

impl Peer {
    pub(super) fn begin_managed_cockpit(
        &mut self,
        ctx: &PttEventLoopContext,
        epochs: &Epochs,
        edge: DirectEdge,
    ) {
        if self.closed
            || epochs.faulted(edge.id)
            || !ctx.audio_capture.allows_capture()
            || !matches!(*ctx.session_owner.lock(), crate::SessionOwner::Idle)
        {
            return;
        }
        let Some(operation) = self.attachment.operation() else {
            return;
        };
        let control = format!("{:?}", edge.button);
        if let Some(turn) = &self.managed_turn {
            if turn.press.operation != operation
                || turn.press.control != control
                || turn.epochs.len() >= 64
                || (turn.offered && !self.attachment.pending_admission())
            {
                return;
            }
        } else if self.capture.is_some() || self.attachment.pending_identity().is_some() {
            return;
        }
        if !ctx.audio_capture.is_running() && ctx.audio_capture.start(None).is_err() {
            return;
        }
        let Some(producer) = epochs.current_producer() else {
            return;
        };
        let turn = self.managed_turn.get_or_insert_with(|| ManagedTurn {
            press: Press {
                control,
                context: serde_json::json!({"ptt_channel":super::super::context::create_stub_channel_context(edge.slot)}),
                edge: edge.id,
                generation: self.attachment.generation(),
                operation: operation.to_owned(),
            },
            epochs: Vec::new(),
            pending: VecDeque::new(),
            captured_samples: 0,
            offered: false,
            open: false,
        });
        if turn.offered && !turn.open {
            if !self.attachment.press(turn.press.clone()) {
                return;
            }
            turn.open = true;
        }
        turn.epochs.push(edge.id);
        if turn.offered {
            if let Some(lease) = &mut self.lease {
                lease.epochs.push(edge.id);
            }
        }
        turn.pending.push_back(LocalCapture {
            tagged: TaggedCapture::new(edge.id, producer),
            pcm: Vec::new(),
        });
        self.attachment.interrupt_output(self.sink.as_ref());
    }

    pub(super) fn classify_cockpit(
        &mut self,
        recognizer: &LocalStartRecognizer,
    ) -> Option<ManagedRecognition> {
        let turn = self.managed_turn.as_mut()?;
        // A fresh press can capture while a prior utterance's final frames
        // drain. Its offer must not replace that utterance's write lease.
        if (!turn.offered && self.lease.is_some()) || !turn.pending.front()?.tagged.ready() {
            return None;
        }
        let capture = turn.pending.pop_front()?;
        let first_epoch = turn.press.edge;
        let generation = turn.press.generation;
        let recognizer = recognizer.clone();
        Some(Box::pin(async move {
            let epoch = capture.tagged.epoch;
            let classification = recognizer.classify_end(epoch, &capture.pcm).await;
            ClassifiedSpan {
                first_epoch,
                generation,
                epoch,
                pcm: capture.pcm,
                classification,
            }
        }))
    }

    /// Returns true only when a still-current voice command actually ended the operation.
    pub(super) fn apply_cockpit_recognition(
        &mut self,
        handler: &PttHandler,
        epochs: &Epochs,
        result: ClassifiedSpan,
    ) -> bool {
        let Some(turn) = self.managed_turn.as_ref().filter(|turn| {
            turn.press.edge == result.first_epoch
                && self.attachment.operation() == Some(turn.press.operation.as_str())
        }) else {
            return false;
        };
        if self.closed
            || self.attachment.generation() != result.generation
            || epochs.faulted(result.epoch)
        {
            return false;
        }
        let mut ended = false;
        if matches!(result.classification, EndRecognition::End) {
            let accepted_epochs = turn.epochs.clone();
            handler.publish_local_cockpit_command(&accepted_epochs, || {
                self.end();
                ended = true;
            });
        }
        if ended {
            return true;
        }
        let Some(turn) = &mut self.managed_turn else {
            return false;
        };
        if matches!(result.classification, EndRecognition::OrdinarySpeech) {
            if !turn.offered && self.attachment.press(turn.press.clone()) {
                if let Some((operation, utterance)) = self.attachment.pending_identity() {
                    self.lease = Some(super::Lease {
                        operation,
                        utterance,
                        epochs: turn.epochs.clone(),
                        last_press: turn.press.clone(),
                        radio: None,
                    });
                    turn.offered = true;
                    turn.open = true;
                }
            }
            if turn.open {
                self.attachment.capture(&turn.press, &result.pcm);
            }
        }
        if turn.pending.is_empty() {
            if turn.open {
                self.attachment.release(&turn.press);
                turn.open = false;
            } else if !turn.offered {
                self.managed_turn = None;
            }
        }
        false
    }

    pub(super) fn reap_managed_cockpit(&mut self, epochs: &Epochs) {
        let Some(turn) = &self.managed_turn else {
            return;
        };
        for capture in &turn.pending {
            if capture.tagged.timed_out() {
                epochs.publish_retirement(capture.tagged.epoch);
            }
        }
        if self.attachment.operation() != Some(turn.press.operation.as_str())
            || (turn.offered && self.attachment.pending_identity().is_none())
            || (!turn.offered && turn.epochs.iter().any(|epoch| epochs.faulted(*epoch)))
        {
            self.managed_turn = None;
        }
    }
}
