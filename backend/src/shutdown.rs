//! Graceful shutdown signal handling for the HTTP server.
//!
//! Docker and systemd stop a service by sending `SIGTERM` (and `SIGKILL`
//! after their stop grace period), while a developer stops a foreground
//! process with Ctrl+C (`SIGINT`). Listening for both lets Axum stop
//! accepting new connections and drain in-flight requests instead of
//! dropping them mid-flight on every deploy or restart.

use std::future::Future;

/// Wait for the first shutdown signal and return its name for logging.
///
/// Resolves on Ctrl+C (`SIGINT`) on every platform and additionally on
/// `SIGTERM` on Unix, which is what Docker/systemd send when stopping the
/// service. The caller passes this future to Axum's
/// `with_graceful_shutdown`, so the server stops accepting new
/// connections once it resolves and only exits after in-flight requests
/// have finished. There is deliberately no hard timeout here: a hung
/// request can extend shutdown, and the final bound stays with the
/// supervisor's stop grace period (`SIGKILL` afterwards).
pub async fn shutdown_signal() -> &'static str {
    #[cfg(unix)]
    let terminate = terminate_signal();
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    wait_for_shutdown(ctrl_c_signal(), terminate).await
}

/// Race the two signal futures and name whichever fires first.
///
/// Kept generic over the futures so the selection logic is unit-testable
/// without sending real signals to the test process.
async fn wait_for_shutdown<CtrlC, Terminate>(ctrl_c: CtrlC, terminate: Terminate) -> &'static str
where
    CtrlC: Future<Output = ()>,
    Terminate: Future<Output = ()>,
{
    tokio::select! {
        () = ctrl_c => "SIGINT",
        () = terminate => "SIGTERM",
    }
}

/// Resolve when Ctrl+C (`SIGINT`) is received.
///
/// If the handler cannot be installed the future stays pending instead of
/// resolving: a spurious resolution would shut the server down at startup,
/// while a missing handler only loses graceful handling of that signal.
async fn ctrl_c_signal() {
    if let Err(error) = tokio::signal::ctrl_c().await {
        tracing::error!(
            %error,
            "failed to install Ctrl+C handler; SIGINT will not trigger graceful shutdown"
        );
        std::future::pending::<()>().await;
    }
}

/// Resolve when `SIGTERM` is received (Unix only).
///
/// Same failure policy as [`ctrl_c_signal`]: log and stay pending rather
/// than resolving spuriously and stopping the server.
#[cfg(unix)]
async fn terminate_signal() {
    match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
        Ok(mut stream) => {
            stream.recv().await;
        }
        Err(error) => {
            tracing::error!(
                %error,
                "failed to install SIGTERM handler; SIGTERM will not trigger graceful shutdown"
            );
            std::future::pending::<()>().await;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::wait_for_shutdown;

    #[tokio::test]
    async fn ctrl_c_resolves_as_sigint() {
        let signal = wait_for_shutdown(std::future::ready(()), std::future::pending()).await;
        assert_eq!(signal, "SIGINT");
    }

    #[tokio::test]
    async fn terminate_resolves_as_sigterm() {
        let signal = wait_for_shutdown(std::future::pending(), std::future::ready(())).await;
        assert_eq!(signal, "SIGTERM");
    }

    #[tokio::test]
    async fn no_signal_keeps_waiting() {
        let result = tokio::time::timeout(
            Duration::from_millis(50),
            wait_for_shutdown(std::future::pending(), std::future::pending()),
        )
        .await;
        assert!(
            result.is_err(),
            "shutdown must not resolve without a signal"
        );
    }
}
