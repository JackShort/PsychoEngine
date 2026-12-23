//! The signals that ask a server to stop.
//!
//! Unix sends SIGTERM or SIGINT. Windows has no SIGTERM. A console program is
//! told of Ctrl+C and Ctrl+Break, and of its window closing, the user logging
//! off and the system shutting down. After the last three Windows ends the
//! process itself within a few seconds.
use std::{future::Future, io::Result, pin::Pin, task::Poll};

#[cfg(unix)]
pub(super) struct Stop([tokio::signal::unix::Signal; 2]);
#[cfg(windows)]
pub(super) struct Stop {
    interrupt: tokio::signal::windows::CtrlC,
    pause: tokio::signal::windows::CtrlBreak,
    close: tokio::signal::windows::CtrlClose,
    logoff: tokio::signal::windows::CtrlLogoff,
    shutdown: tokio::signal::windows::CtrlShutdown,
}

impl Stop {
    /// Listen from now on. Call it inside a runtime.
    #[cfg(unix)]
    pub fn listen() -> Result<Self> {
        use tokio::signal::unix::{SignalKind, signal};
        Ok(Self([signal(SignalKind::terminate())?, signal(SignalKind::interrupt())?]))
    }
    #[cfg(windows)]
    pub fn listen() -> Result<Self> {
        use tokio::signal::windows as os;
        Ok(Self {
            interrupt: os::ctrl_c()?,
            pause: os::ctrl_break()?,
            close: os::ctrl_close()?,
            logoff: os::ctrl_logoff()?,
            shutdown: os::ctrl_shutdown()?,
        })
    }
    /// Wait for the next request to stop.
    pub async fn next(&mut self) {
        #[cfg(unix)]
        let mut signals: Vec<Pin<Box<dyn Future<Output = Option<()>> + '_>>> =
            self.0.iter_mut().map(|s| Box::pin(s.recv()) as _).collect();
        #[cfg(windows)]
        let mut signals: [Pin<Box<dyn Future<Output = Option<()>> + '_>>; 5] = [
            Box::pin(self.interrupt.recv()),
            Box::pin(self.pause.recv()),
            Box::pin(self.close.recv()),
            Box::pin(self.logoff.recv()),
            Box::pin(self.shutdown.recv()),
        ];
        std::future::poll_fn(|cx| {
            // Poll them all, so each registers this task for wakeup.
            let ready = signals.iter_mut().filter_map(|s| s.as_mut().poll(cx).is_ready().then_some(())).count();
            if ready > 0 { Poll::Ready(()) } else { Poll::Pending }
        })
        .await
    }
}
