//! Coalesce SystemConfiguration notifications for NAT discovery.
use anyhow::Result;
use std::ffi::c_void;
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};
use tokio::sync::Notify;

pub(crate) use super::device_profile::lan_ipv4_addresses;
pub(crate) use super::route::current;
#[cfg(feature = "controller")]
pub(crate) use super::route::{Fingerprint, fingerprint};

#[cfg(feature = "controller")]
pub(crate) struct ConnectionEvents {
    changes: Arc<Changes>,
    watcher: Option<Watcher>,
}

#[cfg(feature = "controller")]
impl ConnectionEvents {
    pub(crate) fn new() -> Self {
        let changes = Arc::new(Changes::default());
        let watcher = Watcher::new(changes.clone()).ok();
        Self { changes, watcher }
    }

    pub(crate) fn path(&self) -> Option<Fingerprint> {
        self.watcher.as_ref().map(|_| fingerprint())
    }

    pub(crate) async fn next(&mut self) -> farwing_client_core::session::signal::ice::NetworkEvent {
        use farwing_client_core::session::signal::ice::NetworkEvent;
        if self.watcher.is_none() {
            return std::future::pending().await;
        }
        self.changes.notify.notified().await;
        NetworkEvent::Route
    }
}

#[derive(Default)]
pub(crate) struct Changes {
    pub notify: Notify,
}

unsafe extern "C" {
    fn fw_macos_network_run(
        changes: *const c_void,
        notify: unsafe extern "C" fn(*const c_void),
        sender: *const c_void,
        ready: unsafe extern "C" fn(*const c_void, *mut c_void),
        local_source: bool,
    ) -> i32;
    fn fw_macos_network_stop(run_loop: *mut c_void);
}

struct RunLoop(*mut c_void);
// The worker hands off one retained reference for cross-thread wakeup and release.
unsafe impl Send for RunLoop {}

impl Drop for RunLoop {
    fn drop(&mut self) {
        unsafe { fw_macos_network_stop(self.0) };
    }
}

unsafe extern "C" fn notify(ctx: *const c_void) {
    // The worker holds its Arc until the run loop source is invalidated.
    unsafe { &*ctx.cast::<Changes>() }.notify.notify_waiters();
}

unsafe extern "C" fn ready(ctx: *const c_void, run_loop: *mut c_void) {
    let sender = unsafe { &*ctx.cast::<mpsc::Sender<RunLoop>>() };
    let _ = sender.send(RunLoop(run_loop));
}

pub(crate) struct Watcher {
    run_loop: Option<RunLoop>,
    worker: Option<JoinHandle<i32>>,
}

#[derive(Debug, thiserror::Error)]
#[error("failed to register SCDynamicStore network notifications (status={0})")]
struct RegistrationError(i32);

impl Watcher {
    pub(crate) fn new(changes: Arc<Changes>) -> Result<Self> {
        Self::start(changes, false)
    }

    fn start(changes: Arc<Changes>, local_source: bool) -> Result<Self> {
        let (sender, receiver) = mpsc::channel::<RunLoop>();
        let worker = thread::Builder::new()
            .name("macos-net-watch".into())
            .spawn(move || unsafe {
                fw_macos_network_run(
                    Arc::as_ptr(&changes).cast(),
                    notify,
                    std::ptr::from_ref(&sender).cast(),
                    ready,
                    local_source,
                )
            })?;
        let Ok(run_loop) = receiver.recv() else {
            let status = worker.join().unwrap_or(-1);
            return Err(RegistrationError(status).into());
        };
        Ok(Self {
            run_loop: Some(run_loop),
            worker: Some(worker),
        })
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        drop(self.run_loop.take());
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn immediate_drop_joins_and_releases_changes() {
        let (done, result) = mpsc::channel();
        thread::spawn(move || {
            let changes = Arc::new(Changes::default());
            match Watcher::new(changes.clone()) {
                Ok(watcher) => drop(watcher),
                // The sandbox denies the configd bootstrap lookup (BOOTSTRAP_NOT_PRIVILEGED).
                Err(error) if matches!(error.downcast_ref(), Some(RegistrationError(1100))) => {}
                Err(error) => panic!("{error}"),
            }
            assert_eq!(Arc::strong_count(&changes), 1);
            for _ in 0..4 {
                let watcher = Watcher::start(changes.clone(), true).unwrap();
                assert_eq!(Arc::strong_count(&changes), 2);
                drop(watcher);
                assert_eq!(Arc::strong_count(&changes), 1);
            }
            done.send(()).unwrap();
        });
        result.recv_timeout(Duration::from_secs(5)).unwrap();
    }

    #[tokio::test]
    async fn callback_wakes_all_current_waiters_only() {
        let changes = Changes::default();
        let first = changes.notify.notified();
        let second = changes.notify.notified();
        unsafe { notify(std::ptr::from_ref(&changes).cast()) };
        tokio::time::timeout(Duration::from_secs(1), async {
            first.await;
            second.await;
        })
        .await
        .unwrap();
        assert!(
            tokio::time::timeout(Duration::from_millis(5), changes.notify.notified())
                .await
                .is_err()
        );
    }
}
