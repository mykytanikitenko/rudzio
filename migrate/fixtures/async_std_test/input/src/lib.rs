// TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
// TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
pub async fn hello() -> &'static str {
    "world"
}
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file

#[cfg(test)]
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
// TODO(lint/non-rudzio-test-attribute): Non-rudzio test registration attributes are forbidden — the workspace has migrated to rudzio. Replace `#[test]`, `#[tokio::test]`, `#[compio::test]`, `#[async_std::test]`, `#[rstest]`, `#[test_case]`, or `#[bench]` with `#[rudzio::test]` inside a `#[rudzio::suite(...)]` module. `#[cfg(test)]`/`#[cfg(any(test, rudzio_test))]` gates are allowed and not flagged.
mod tests {
    use super::*;
// TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).

    // TODO(lint/non-rudzio-test-attribute): Non-rudzio test registration attributes are forbidden — the workspace has migrated to rudzio. Replace `#[test]`, `#[tokio::test]`, `#[compio::test]`, `#[async_std::test]`, `#[rstest]`, `#[test_case]`, or `#[bench]` with `#[rudzio::test]` inside a `#[rudzio::suite(...)]` module. `#[cfg(test)]`/`#[cfg(any(test, rudzio_test))]` gates are allowed and not flagged.
    #[async_std::test]
    async fn greets() {
        // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        assert_eq!(hello().await, "world");
    }
}
