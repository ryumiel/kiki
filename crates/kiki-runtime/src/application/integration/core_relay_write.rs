//! Local submission fence for one authenticated, grant-backed Core relay.
//!
//! The Integration owner constructs publications from its owned runtime
//! handle and observations. Wire identifiers are used only for correlation.

use std::{
    io,
    sync::{Arc, Mutex},
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct PublicationRef {
    pub(crate) provider: String,
    pub(crate) publication: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct MissionRef {
    pub(crate) mission: String,
    pub(crate) generation: u64,
    pub(crate) player_revision: u64,
    // Local-only identity, never populated from wire identifiers.
    pub(crate) catalog_revision: u64,
    pub(crate) aircraft: Option<String>,
}

pub(crate) struct Invocation<'a> {
    pub(crate) conversation: &'a str,
    pub(crate) publication: &'a PublicationRef,
    pub(crate) call_id: u64,
    pub(crate) request: &'a [u8],
}

pub(crate) trait LocalCoreWriter {
    type Output;

    /// Check the local instance and mission at the actual bounded submission.
    /// The writer may return an error but must not schedule a later unguarded write.
    fn try_submit(
        &self,
        instance: &str,
        mission: &MissionRef,
        request: &[u8],
    ) -> io::Result<Self::Output>;
}

pub(crate) struct VerifiedPublication<W> {
    pub(crate) instance: String,
    pub(crate) reference: PublicationRef,
    pub(crate) mission: Option<MissionRef>,
    pub(crate) owned_writer: Arc<W>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Withdrawal {
    pub(crate) request_id: u32,
    pub(crate) publication: PublicationRef,
}

enum Phase<W> {
    Initial,
    Published(VerifiedPublication<W>),
    AwaitingReceipt {
        instance: String,
        withdrawal: Withdrawal,
    },
    Settled {
        instance: String,
        withdrawal: Withdrawal,
    },
    Detached,
}

struct State<W> {
    phase: Phase<W>,
    conversation: String,
    highest_call: u64,
}

pub(crate) struct CoreRelayWriteGate<W>(Mutex<State<W>>);

impl<W> Default for CoreRelayWriteGate<W> {
    fn default() -> Self {
        Self(Mutex::new(State {
            phase: Phase::Initial,
            conversation: String::new(),
            highest_call: 0,
        }))
    }
}

impl<W: LocalCoreWriter> CoreRelayWriteGate<W> {
    #[cfg(test)]
    fn new(conversation: String) -> Self {
        let gate = Self::default();
        gate.set_conversation(conversation);
        gate
    }

    /// Install an acknowledged publication for the verified local runtime.
    /// A same-instance update pins the same writer; replacement requires the
    /// matching withdrawal receipt and a fresh instance on this connection.
    pub(crate) fn publish(
        &self,
        next: VerifiedPublication<W>,
        previous: Option<&PublicationRef>,
    ) -> bool {
        let Ok(mut state) = self.0.lock() else {
            return false;
        };
        if next.instance.is_empty()
            || next.reference.provider.is_empty()
            || next.reference.publication.is_empty()
        {
            return false;
        }
        let allowed = match &state.phase {
            Phase::Initial => previous.is_none(),
            Phase::Published(current) => {
                previous == Some(&current.reference)
                    && current.instance == next.instance
                    && Arc::ptr_eq(&current.owned_writer, &next.owned_writer)
                    && fresh_revision(&current.reference, &next.reference)
            }
            Phase::Settled {
                instance,
                withdrawal,
            } => {
                previous == Some(&withdrawal.publication)
                    && *instance != next.instance
                    && fresh_revision(&withdrawal.publication, &next.reference)
            }
            Phase::AwaitingReceipt { .. } | Phase::Detached => false,
        };
        if allowed {
            state.phase = Phase::Published(next);
        }
        allowed
    }

    /// Close submission before the caller sends the withdrawal to Rio.
    pub(crate) fn begin_withdrawal(&self, withdrawal: Withdrawal) -> bool {
        let Ok(mut state) = self.0.lock() else {
            return false;
        };
        let Phase::Published(current) = &state.phase else {
            return false;
        };
        if withdrawal.request_id == 0 || withdrawal.publication != current.reference {
            return false;
        }
        state.phase = Phase::AwaitingReceipt {
            instance: current.instance.clone(),
            withdrawal,
        };
        true
    }

    /// The authenticated attachment parser calls this for a `settled` receipt.
    pub(crate) fn settled(&self, receipt: &Withdrawal) -> bool {
        let Ok(mut state) = self.0.lock() else {
            return false;
        };
        let Phase::AwaitingReceipt {
            instance,
            withdrawal,
        } = &state.phase
        else {
            return false;
        };
        if receipt != withdrawal {
            return false;
        }
        state.phase = Phase::Settled {
            instance: instance.clone(),
            withdrawal: withdrawal.clone(),
        };
        true
    }

    pub(crate) fn set_conversation(&self, conversation: String) {
        if let Ok(mut state) = self.0.lock() {
            state.conversation = conversation;
        }
    }

    pub(crate) fn detach(&self) {
        if let Ok(mut state) = self.0.lock() {
            state.phase = Phase::Detached;
        }
    }

    pub(crate) fn reject(&self, call: &Invocation<'_>) -> io::Result<()> {
        let mut state = self.0.lock().map_err(|_| io::ErrorKind::NotConnected)?;
        if call.conversation != state.conversation || call.call_id <= state.highest_call {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let Phase::Published(current) = &state.phase else {
            return Err(io::ErrorKind::NotConnected.into());
        };
        if call.publication != &current.reference || current.mission.is_none() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        state.highest_call = call.call_id;
        Ok(())
    }

    /// Admit and submit under the same fence. The call ID stays consumed even
    /// if submission fails after making an attempt.
    #[cfg(test)]
    pub(crate) fn try_write(&self, call: &Invocation<'_>) -> io::Result<io::Result<W::Output>> {
        self.try_write_retryable(call, false)
    }

    pub(crate) fn try_write_retryable(
        &self,
        call: &Invocation<'_>,
        retryable: bool,
    ) -> io::Result<io::Result<W::Output>> {
        let mut state = self.0.lock().map_err(|_| io::ErrorKind::NotConnected)?;
        if call.conversation != state.conversation || call.call_id <= state.highest_call {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let State {
            phase: Phase::Published(current),
            highest_call,
            ..
        } = &mut *state
        else {
            return Err(io::ErrorKind::NotConnected.into());
        };
        if call.publication != &current.reference {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let mission = current
            .mission
            .as_ref()
            .ok_or(io::ErrorKind::NotConnected)?;
        let result = current
            .owned_writer
            .try_submit(&current.instance, mission, call.request);
        if !retryable || !matches!(&result, Err(error) if error.kind() == io::ErrorKind::WouldBlock)
        {
            *highest_call = call.call_id;
        }
        Ok(result)
    }
}

fn fresh_revision(old: &PublicationRef, new: &PublicationRef) -> bool {
    old.provider == new.provider && old.publication != new.publication
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FixtureWriter {
        instance: &'static str,
        mission: Mutex<MissionRef>,
        writes: Mutex<Vec<Vec<u8>>>,
    }

    impl LocalCoreWriter for FixtureWriter {
        type Output = ();
        fn try_submit(
            &self,
            instance: &str,
            mission: &MissionRef,
            request: &[u8],
        ) -> io::Result<()> {
            if self.instance != instance || *self.mission.lock().unwrap() != *mission {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            self.writes.lock().unwrap().push(request.to_vec());
            Ok(())
        }
    }

    fn mission(revision: u64) -> MissionRef {
        MissionRef {
            mission: "fixture".into(),
            generation: 1,
            player_revision: revision,
            catalog_revision: 0,
            aircraft: None,
        }
    }

    fn reference(publication: &str) -> PublicationRef {
        PublicationRef {
            provider: "attachment-provider".into(),
            publication: publication.into(),
        }
    }

    fn writer(instance: &'static str) -> Arc<FixtureWriter> {
        Arc::new(FixtureWriter {
            instance,
            mission: Mutex::new(mission(1)),
            writes: Mutex::new(Vec::new()),
        })
    }

    fn publication(
        writer: &Arc<FixtureWriter>,
        reference: &PublicationRef,
        mission: Option<MissionRef>,
    ) -> VerifiedPublication<FixtureWriter> {
        VerifiedPublication {
            instance: writer.instance.into(),
            reference: reference.clone(),
            mission,
            owned_writer: writer.clone(),
        }
    }

    fn call<'a>(id: u64, reference: &'a PublicationRef, request: &'a [u8]) -> Invocation<'a> {
        Invocation {
            conversation: "conversation",
            publication: reference,
            call_id: id,
            request,
        }
    }

    #[test]
    fn delayed_write_cannot_reach_replacement_and_receipt_is_correlated() {
        let gate = CoreRelayWriteGate::new("conversation".into());
        let core = writer("original");
        let replacement = writer("replacement");
        let p1 = reference("p1");
        let p2 = reference("p2");
        let p3 = reference("p3");
        assert!(gate.publish(publication(&core, &p1, Some(mission(1))), None));
        let delayed = call(1, &p1, b"delayed");
        *core.mission.lock().unwrap() = mission(2);
        assert!(gate.try_write(&delayed).unwrap().is_err());
        assert!(gate.publish(publication(&core, &p2, Some(mission(2))), Some(&p1)));
        let withdrawal = Withdrawal {
            request_id: 20,
            publication: p2.clone(),
        };
        assert!(gate.begin_withdrawal(withdrawal.clone()));
        assert!(!gate.publish(publication(&replacement, &p3, Some(mission(1))), Some(&p2)));
        assert!(gate.try_write(&call(2, &p2, b"offline")).is_err());
        assert!(!gate.settled(&Withdrawal {
            request_id: 21,
            publication: p2.clone()
        }));
        assert!(!gate.settled(&Withdrawal {
            request_id: 20,
            publication: p1.clone()
        }));
        assert!(gate.settled(&withdrawal));
        assert!(gate.publish(publication(&replacement, &p3, Some(mission(1))), Some(&p2)));
        assert!(gate.try_write(&delayed).is_err());
        let fresh = call(3, &p3, b"fresh");
        assert!(gate.try_write(&fresh).unwrap().is_ok());
        assert!(gate.try_write(&fresh).is_err());
        assert!(core.writes.lock().unwrap().is_empty());
        assert_eq!(*replacement.writes.lock().unwrap(), [b"fresh".to_vec()]);
    }

    #[test]
    fn local_admission_requires_unchanged_writer_mission_and_conversation() {
        let gate = CoreRelayWriteGate::new("conversation".into());
        let core = writer("same-id");
        let lookalike = writer("same-id");
        let p1 = reference("p1");
        let p2 = reference("p2");
        assert!(gate.publish(publication(&core, &p1, None), None));
        assert!(gate.try_write(&call(1, &p1, b"no mission")).is_err());
        assert!(!gate.publish(publication(&lookalike, &p2, Some(mission(1))), Some(&p1)));
        assert!(gate.publish(publication(&core, &p2, Some(mission(1))), Some(&p1)));
        gate.set_conversation("restarted".into());
        assert!(gate.try_write(&call(2, &p2, b"old conversation")).is_err());
        let current = Invocation {
            conversation: "restarted",
            ..call(2, &p2, b"current")
        };
        assert!(gate.try_write(&current).unwrap().is_ok());
        gate.detach();
        assert!(!gate.publish(publication(&lookalike, &p1, Some(mission(1))), None));
        assert!(gate
            .try_write(&Invocation {
                call_id: 3,
                ..current
            })
            .is_err());
        assert_eq!(*core.writes.lock().unwrap(), [b"current".to_vec()]);
        assert!(lookalike.writes.lock().unwrap().is_empty());
    }

    #[test]
    fn withdrawal_and_actual_submission_share_the_same_fence() {
        use std::{sync::mpsc, thread, time::Duration};

        struct PausedSubmission {
            entered: mpsc::Sender<()>,
            release: Mutex<mpsc::Receiver<()>>,
        }

        impl LocalCoreWriter for PausedSubmission {
            type Output = ();
            fn try_submit(&self, instance: &str, _: &MissionRef, _: &[u8]) -> io::Result<()> {
                assert_eq!(instance, "original");
                self.entered.send(()).unwrap();
                self.release
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(2))
                    .unwrap();
                Ok(())
            }
        }

        let gate = CoreRelayWriteGate::new("conversation".into());
        let reference = reference("p1");
        let (entered, observed) = mpsc::channel();
        let (release, paused) = mpsc::channel();
        assert!(gate.publish(
            VerifiedPublication {
                instance: "original".into(),
                reference: reference.clone(),
                mission: Some(mission(1)),
                owned_writer: Arc::new(PausedSubmission {
                    entered,
                    release: Mutex::new(paused)
                }),
            },
            None
        ));
        thread::scope(|scope| {
            let writing = scope.spawn(|| gate.try_write(&call(1, &reference, b"first")));
            observed.recv_timeout(Duration::from_secs(2)).unwrap();
            assert!(matches!(
                gate.0.try_lock(),
                Err(std::sync::TryLockError::WouldBlock)
            ));
            let withdrawal = scope.spawn(|| {
                gate.begin_withdrawal(Withdrawal {
                    request_id: 3,
                    publication: reference.clone(),
                })
            });
            release.send(()).unwrap();
            writing.join().unwrap().unwrap().unwrap();
            assert!(withdrawal.join().unwrap());
        });
        assert!(gate.try_write(&call(2, &reference, b"late")).is_err());
    }
}
