mod namespace;

use super::wire::{self, Descriptor, Request, Status};
use super::{FrontendActivationAdmission as Admission, FrontendActivationFailure as Failure};
use namespace::{Claim, Namespace, OwnedPaths};
use parking_lot::Mutex;
use std::future::Future;
use std::io;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{oneshot, watch, Semaphore};
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::{sleep, timeout_at, Instant};

const ATTEMPT: Duration = Duration::from_secs(5);
const READ: Duration = Duration::from_secs(1);
const SHOW: Duration = Duration::from_secs(3);
const PUBLICATION_POLL: Duration = Duration::from_millis(20);

type Dispatch = Arc<dyn Fn(ShowRequest) + Send + Sync>;

/// The host schedules this request on its app thread. Calling it after the
/// deadline or after retirement will skip the Show callback.
pub struct ShowRequest {
    deadline: Instant,
    live: Arc<Mutex<bool>>,
    reply: oneshot::Sender<bool>,
}

impl ShowRequest {
    /// Invoke the host's existing presentation-only Show. This closure must
    /// not acquire a new native session or other application resource.
    pub fn run(self, show: impl FnOnce() -> bool) {
        let eligible =
            || *self.live.lock() && Instant::now() < self.deadline && !self.reply.is_closed();
        let shown = eligible() && show() && eligible();
        let _ = self.reply.send(shown);
    }
}

/// The host retains this noncloneable guard through all Frontend effects.
pub struct FrontendInstanceGuard {
    paths: OwnedPaths,
    setup: Option<watch::Sender<Option<Dispatch>>>,
    live: Arc<Mutex<bool>>,
    retired: watch::Sender<bool>,
    worker: JoinHandle<()>,
}

impl FrontendInstanceGuard {
    /// Publish the app-thread dispatcher once setup completes. The dispatcher
    /// must enqueue the request without blocking the listener.
    pub fn set_show_dispatcher(
        &mut self,
        dispatch: impl Fn(ShowRequest) + Send + Sync + 'static,
    ) -> bool {
        *self.live.lock()
            && self
                .setup
                .take()
                .is_some_and(|setup| setup.send(Some(Arc::new(dispatch))).is_ok())
    }

    /// Fence late callbacks before the host starts tearing down its effects.
    pub fn fence(&self) {
        *self.live.lock() = false;
        self.retired.send_replace(true);
    }

    /// Call after confirming cleanup of all other owned Frontend effects.
    /// An error leaves custody quarantined through process exit.
    pub async fn finish(mut self) -> Result<(), Failure> {
        self.fence();
        (&mut self.worker)
            .await
            .map_err(|_| Failure::CleanupUnconfirmed)?;
        self.paths
            .cleanup()
            .map_err(|_| Failure::CleanupUnconfirmed)
    }
}

impl Drop for FrontendInstanceGuard {
    fn drop(&mut self) {
        self.fence();
        self.worker.abort();
    }
}

/// Requires an entered Tokio runtime with I/O and time enabled.
pub async fn claim_or_notify() -> Admission {
    let deadline = Instant::now() + ATTEMPT;
    match admit(Namespace::resolve(true), deadline).await {
        Ok(admission) => admission,
        Err(failure) => Admission::Unproven(failure),
    }
}

async fn admit(ns: io::Result<Namespace>, deadline: Instant) -> Result<Admission, Failure> {
    let ns = ns.map_err(|_| Failure::Namespace)?;
    match ns.claim(true).map_err(|_| Failure::Custody)? {
        Claim::Held(lock) => {
            let (paths, listener, descriptor) = OwnedPaths::publish(ns, lock)?;
            let (setup, setup_rx) = watch::channel(None);
            let (retired, retired_rx) = watch::channel(false);
            let live = Arc::new(Mutex::new(true));
            let worker = tokio::spawn(serve(
                listener,
                descriptor,
                setup_rx,
                retired_rx,
                live.clone(),
            ));
            Ok(Admission::Primary(FrontendInstanceGuard {
                paths,
                setup: Some(setup),
                retired,
                live,
                worker,
            }))
        }
        Claim::Busy => {
            if timeout_at(deadline, notify(&ns))
                .await
                .is_ok_and(|result| result.is_ok())
                && Instant::now() < deadline
            {
                Ok(Admission::ActivatedExisting)
            } else {
                Err(Failure::ShowUnconfirmed)
            }
        }
    }
}

async fn notify(ns: &Namespace) -> io::Result<()> {
    let captured = loop {
        match ns.capture() {
            Ok(capture) => break capture,
            Err(e) if e.kind() == io::ErrorKind::NotFound => sleep(PUBLICATION_POLL).await,
            Err(e) => return Err(e),
        }
    };
    let mut stream = UnixStream::connect(ns.socket_path()).await?;
    ns.check_peer(&stream)?;
    ns.confirm(&captured)?;
    let request = Request::new(&captured.descriptor);
    wire::write_frame(&mut stream, &request).await?;
    let reply = wire::read_frame(&mut stream)
        .await
        .ok_or(io::ErrorKind::InvalidData)?;
    ns.confirm(&captured)?;
    if request.confirms(reply) {
        Ok(())
    } else {
        Err(io::ErrorKind::InvalidData.into())
    }
}

/// Offline action. Never constructs the application or a new endpoint.
pub async fn recover_stale() -> Result<(), Failure> {
    recover(Namespace::resolve(false)).await
}

async fn recover(ns: io::Result<Namespace>) -> Result<(), Failure> {
    let ns = ns.map_err(|_| Failure::Namespace)?;
    let Claim::Held(lock) = ns.claim(false).map_err(|_| Failure::Custody)? else {
        return Err(Failure::Custody);
    };
    let capture = ns.capture().map_err(|_| Failure::Custody)?;
    let attempt = timeout_at(
        Instant::now() + ATTEMPT,
        UnixStream::connect(ns.socket_path()),
    )
    .await;
    if !matches!(attempt, Ok(Err(e)) if e.raw_os_error() == Some(nix::libc::ECONNREFUSED)) {
        return Err(Failure::Custody);
    }
    ns.remove_captured(&lock, &capture)
        .map_err(|_| Failure::CleanupUnconfirmed)
}

async fn serve(
    listener: UnixListener,
    descriptor: Descriptor,
    setup: watch::Receiver<Option<Dispatch>>,
    mut retired: watch::Receiver<bool>,
    live: Arc<Mutex<bool>>,
) {
    let descriptor = Arc::new(descriptor);
    let show = Arc::new(Semaphore::new(1));
    let mut peers = JoinSet::new();
    loop {
        tokio::select! {
            biased;
            _ = retired.wait_for(|retired| *retired) => break,
            _ = peers.join_next(), if !peers.is_empty() => {}
            result = listener.accept(), if peers.len() < 8 => {
                let Ok((stream, _)) = result else { break };
                let deadline = Instant::now() + READ;
                peers.spawn(handle_peer(stream, deadline, descriptor.clone(), setup.clone(), show.clone(), live.clone()));
            }
        }
    }
    *live.lock() = false;
    drop(listener);
    peers.shutdown().await;
}

async fn handle_peer(
    mut stream: UnixStream,
    read_deadline: Instant,
    descriptor: Arc<Descriptor>,
    mut setup: watch::Receiver<Option<Dispatch>>,
    show: Arc<Semaphore>,
    live: Arc<Mutex<bool>>,
) {
    if !namespace::same_user(&stream) {
        return;
    }
    let Ok(Some(request)) =
        timeout_at(read_deadline, wire::read_frame::<Request>(&mut stream)).await
    else {
        return;
    };
    if !request.authenticates(&descriptor) || !*live.lock() {
        return;
    }
    let deadline = Instant::now() + SHOW;
    let reservation = show.try_acquire();
    let shown = if reservation.is_ok() {
        within(deadline, async {
            let dispatch = setup.wait_for(Option::is_some).await.ok()?.clone()?;
            let (reply, result) = oneshot::channel();
            dispatch(ShowRequest {
                deadline,
                live: live.clone(),
                reply,
            });
            result.await.ok()
        })
        .await
    } else {
        false
    };
    if shown {
        // Fence and commit a complete positive reply under the same lock.
        // A short write closes the connection without a complete NDJSON reply.
        if let Ok(frame) = wire::encode_frame(&request.reply(Status::Shown)) {
            while matches!(timeout_at(deadline, stream.writable()).await, Ok(Ok(()))) {
                let live = live.lock();
                if !*live || Instant::now() >= deadline {
                    break;
                }
                match stream.try_write(&frame) {
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => continue,
                    _ => return,
                }
            }
        }
    }
    let _ = timeout_at(
        Instant::now() + READ,
        wire::write_frame(&mut stream, &request.reply(Status::Unavailable)),
    )
    .await;
}

async fn within(deadline: Instant, operation: impl Future<Output = Option<bool>>) -> bool {
    matches!(timeout_at(deadline, operation).await, Ok(Some(true)))
}

#[cfg(test)]
mod tests;
