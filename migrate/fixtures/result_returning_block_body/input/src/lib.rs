// TODO(lint/shared-error-types): error type `ParseIntError` is returned by 4 functions; give each function its own error type and wrap shared causes as variants
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
// TODO(lint/shared-error-types): error type `ParseIntError` is returned by 4 functions; give each function its own error type and wrap shared causes as variants
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
pub fn parse_u8(s: &str) -> Result<u8, std::num::ParseIntError> {
    s.parse()
}
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file

#[cfg(test)]
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
mod tests {
    use super::*;

    // The body is a block expression `{ ... ; Ok(()) }` — the outer
    // `Stmt::Expr` is a block, not an `Ok(...)` call. An
    // TODO(lint/non-rudzio-test-attribute): Non-rudzio test registration attributes are forbidden — the workspace has migrated to rudzio. Replace `#[test]`, `#[tokio::test]`, `#[compio::test]`, `#[async_std::test]`, `#[rstest]`, `#[test_case]`, or `#[bench]` with `#[rudzio::test]` inside a `#[rudzio::suite(...)]` module. `#[cfg(test)]`/`#[cfg(any(test, rudzio_test))]` gates are allowed and not flagged.
    // `ends_with_ok` heuristic that only peeks at the top-level tail
    // TODO(lint/test-returns-anyhow-result): Test functions must return `anyhow::Result<...>` so failures propagate as errors instead of panicking. Add `-> anyhow::Result<()>` to the signature.
    // expression would miss the inner `Ok` and double-append its
    // own. Capturing the ORIGINAL return type keeps this clean.
    // TODO(lint/non-rudzio-test-attribute): Non-rudzio test registration attributes are forbidden — the workspace has migrated to rudzio. Replace `#[test]`, `#[tokio::test]`, `#[compio::test]`, `#[async_std::test]`, `#[rstest]`, `#[test_case]`, or `#[bench]` with `#[rudzio::test]` inside a `#[rudzio::suite(...)]` module. `#[cfg(test)]`/`#[cfg(any(test, rudzio_test))]` gates are allowed and not flagged.
    // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
    #[test]
    // TODO(lint/test-returns-anyhow-result): Test functions must return `anyhow::Result<...>` so failures propagate as errors instead of panicking. Add `-> anyhow::Result<()>` to the signature.
    fn parses_via_block_body() -> Result<(), std::num::ParseIntError> {
        {
            let n = parse_u8("42")?;
            // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
            assert_eq!(n, 42);
            Ok(())
        }
    }
}
