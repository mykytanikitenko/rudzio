#[path = "common/mod.rs"]
mod common;

// TODO(lint/non-rudzio-test-attribute): Non-rudzio test registration attributes are forbidden — the workspace has migrated to rudzio. Replace `#[test]`, `#[tokio::test]`, `#[compio::test]`, `#[async_std::test]`, `#[rstest]`, `#[test_case]`, or `#[bench]` with `#[rudzio::test]` inside a `#[rudzio::suite(...)]` module. `#[cfg(test)]`/`#[cfg(any(test, rudzio_test))]` gates are allowed and not flagged.
// TODO(lint/non-rudzio-test-attribute): Non-rudzio test registration attributes are forbidden — the workspace has migrated to rudzio. Replace `#[test]`, `#[tokio::test]`, `#[compio::test]`, `#[async_std::test]`, `#[rstest]`, `#[test_case]`, or `#[bench]` with `#[rudzio::test]` inside a `#[rudzio::suite(...)]` module. `#[cfg(test)]`/`#[cfg(any(test, rudzio_test))]` gates are allowed and not flagged.
// TODO(lint/test-returns-anyhow-result): Test functions must return `anyhow::Result<...>` so failures propagate as errors instead of panicking. Add `-> anyhow::Result<()>` to the signature.
#[test]
// TODO(lint/test-returns-anyhow-result): Test functions must return `anyhow::Result<...>` so failures propagate as errors instead of panicking. Add `-> anyhow::Result<()>` to the signature.
fn trait_impl_skip() {
    let outcome = common::run_case(
        include_str!("fixtures/trait_impl_skip_input.rs"),
        include_str!("fixtures/trait_impl_skip_expected.rs"),
        // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        0,
    // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
    );
    // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
    // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
    assert_eq!(outcome.transformed, 0);
    // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
    assert!(outcome.skipped >= 1, "expected at least one skip log, got {}", outcome.skipped);
    // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
    assert!(
        outcome.logs.iter().any(|l| l.contains("PartialEq::eq")),
        "expected a PartialEq::eq skip log, got {:?}",
        outcome.logs,
    );
}
