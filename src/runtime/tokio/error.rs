//! Conversion helpers between tokio's task errors and [`JoinError`].

// TODO(lint/tokio-path): forbidden `tokio::` path; compio is the project's only runtime — use `compio::runtime::spawn`, `compio::signal`, `compio::time`, etc. The sole permitted Tokio-family API is `tokio_util`'s `CancellationToken`/`TaskTracker` (via `rudzio::tokio_util`); every `tokio::` spawn/runtime/attribute/macro/module path is rejected.
// TODO(lint/tokio-path): forbidden `tokio::` path; compio is the project's only runtime — use `compio::runtime::spawn`, `compio::signal`, `compio::time`, etc. The sole permitted Tokio-family API is `tokio_util`'s `CancellationToken`/`TaskTracker` (via `rudzio::tokio_util`); every `tokio::` spawn/runtime/attribute/macro/module path is rejected.
use tokio::task::JoinError as TokioJoinError;

use crate::runtime::JoinError;

/// Convert a tokio [`TokioJoinError`] into the framework's [`JoinError`].
#[inline]
pub(crate) fn tokio_join_error_to_join_error(err: TokioJoinError) -> JoinError {
    if err.is_panic() {
        JoinError::panicked(err)
    } else {
        JoinError::cancelled(err)
    }
}
