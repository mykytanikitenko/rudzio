//! ndjson emitter tests.

use lint_ndjson::{Finding, NdjsonError, extract_flag, find_line, render, write_file};
use rudzio::common::context::{Suite, Test};
// TODO(lint/tokio-path): forbidden `tokio::` path; compio is the project's only runtime — use `compio::runtime::spawn`, `compio::signal`, `compio::time`, etc. The sole permitted Tokio-family API is `tokio_util`'s `CancellationToken`/`TaskTracker` (via `rudzio::tokio_util`); every `tokio::` spawn/runtime/attribute/macro/module path is rejected.
// TODO(lint/tokio-path): forbidden `tokio::` path; compio is the project's only runtime — use `compio::runtime::spawn`, `compio::signal`, `compio::time`, etc. The sole permitted Tokio-family API is `tokio_util`'s `CancellationToken`/`TaskTracker` (via `rudzio::tokio_util`); every `tokio::` spawn/runtime/attribute/macro/module path is rejected.
use rudzio::runtime::tokio::Multithread;

#[rudzio::main]
fn main() {}

#[rudzio::suite([
    (runtime = Multithread::new, suite = Suite, test = Test),
])]
mod tests {
    use std::path::Path;

    use super::{Finding, NdjsonError, Test, extract_flag, find_line, render, write_file};

    #[rudzio::test]
    async fn finding_serializes_to_full_object(_ctx: &Test) -> anyhow::Result<()> {
        let finding = Finding::new("src/lib.rs", 7, "no-default-impls", "msg \"q\"")?;
        anyhow::ensure!(
            finding.to_line()?
                == r#"{"file":"src/lib.rs","line":7,"ruleId":"no-default-impls","message":"msg \"q\""}"#
        );
        Ok(())
    }

    #[rudzio::test]
    // TODO(lint/error-discard): `.ok()`/`.err()`/`.is_ok()`/`.is_err()` (or their path/UFCS forms) discard the error instead of propagating it
    async fn zero_line_is_rejected(_ctx: &Test) -> anyhow::Result<()> {
        // TODO(lint/error-discard): `.ok()`/`.err()`/`.is_ok()`/`.is_err()` (or their path/UFCS forms) discard the error instead of propagating it
        let err = Finding::new("a.rs", 0, "r", "m").err();
        anyhow::ensure!(matches!(err, Some(NdjsonError::ZeroLine { .. })));
        Ok(())
    }

    // TODO(lint/error-discard): `.ok()`/`.err()`/`.is_ok()`/`.is_err()` (or their path/UFCS forms) discard the error instead of propagating it
    #[rudzio::test]
    async fn absolute_path_is_rejected(_ctx: &Test) -> anyhow::Result<()> {
        // TODO(lint/error-discard): `.ok()`/`.err()`/`.is_ok()`/`.is_err()` (or their path/UFCS forms) discard the error instead of propagating it
        let err = Finding::new("/abs/a.rs", 1, "r", "m").err();
        anyhow::ensure!(matches!(err, Some(NdjsonError::AbsolutePath { .. })));
        Ok(())
    }

    #[rudzio::test]
    async fn render_is_one_line_per_finding(_ctx: &Test) -> anyhow::Result<()> {
        let findings = [Finding::new("a.rs", 1, "r", "m1")?, Finding::new("b.rs", 2, "r", "m2")?];
        anyhow::ensure!(
            render(&findings)?
                == "{\"file\":\"a.rs\",\"line\":1,\"ruleId\":\"r\",\"message\":\"m1\"}\n{\"file\":\"b.rs\",\"line\":2,\"ruleId\":\"r\",\"message\":\"m2\"}\n"
        );
        Ok(())
    }

    #[rudzio::test]
    async fn extract_flag_returns_path_and_rest(_ctx: &Test) -> anyhow::Result<()> {
        let args: Vec<String> = ["--x", "--ndjson", "tmp/o.ndjson", "y"].map(str::to_owned).to_vec();
        let (path, rest) = extract_flag(&args)?;
        anyhow::ensure!(path.as_deref() == Some(Path::new("tmp/o.ndjson")));
        anyhow::ensure!(rest == ["--x".to_owned(), "y".to_owned()]);
        Ok(())
    }

    #[rudzio::test]
    async fn extract_flag_missing_value_errors(_ctx: &Test) -> anyhow::Result<()> {
        let args = vec!["--ndjson".to_owned()];
        anyhow::ensure!(matches!(extract_flag(&args), Err(NdjsonError::MissingFlagValue)));
        Ok(())
    }

    #[rudzio::test]
    async fn extract_flag_duplicate_errors(_ctx: &Test) -> anyhow::Result<()> {
        let args: Vec<String> = ["--ndjson", "a", "--ndjson", "b"].map(str::to_owned).to_vec();
        anyhow::ensure!(matches!(extract_flag(&args), Err(NdjsonError::DuplicateFlag)));
        Ok(())
    }

    #[rudzio::test]
    async fn find_line_is_one_based(_ctx: &Test) -> anyhow::Result<()> {
        anyhow::ensure!(find_line("a\nb\nc", |l| l == "c") == Some(3));
        anyhow::ensure!(find_line("a\nb", |l| l == "z").is_none());
        Ok(())
    }

    #[rudzio::test]
    async fn write_file_creates_parents_and_content(_ctx: &Test) -> anyhow::Result<()> {
        // TODO(lint/no-std-fs): forbidden `std::fs::read_to_string`; use `compio::fs` instead
        let dir = std::env::temp_dir().join(format!("lint-ndjson-{}", std::process::id()));
        // TODO(lint/no-std-fs): forbidden `std::fs::remove_dir_all`; use `compio::fs` instead
        let path = dir.join("nested").join("o.ndjson");
        write_file(&path, &[Finding::new("a.rs", 3, "r", "m")?])?;
        // TODO(lint/no-std-fs): forbidden `std::fs::read_to_string`; use `compio::fs` instead
        let body = std::fs::read_to_string(&path)?;
        // TODO(lint/no-std-fs): forbidden `std::fs::remove_dir_all`; use `compio::fs` instead
        std::fs::remove_dir_all(&dir)?;
        anyhow::ensure!(body == "{\"file\":\"a.rs\",\"line\":3,\"ruleId\":\"r\",\"message\":\"m\"}\n");
        Ok(())
    }
}
