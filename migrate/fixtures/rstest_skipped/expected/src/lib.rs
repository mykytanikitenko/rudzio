// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
pub fn prefix_matches(haystack: &str, needle: &str) -> bool {
    haystack.starts_with(needle)
}
#[cfg(any(test, rudzio_test))]
#[::rudzio::suite(
    [(
        runtime = ::rudzio::runtime::tokio::Multithread::new,
        suite = ::rudzio::common::context::Suite,
        test = ::rudzio::common::context::Test,
    ),
    ]
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
)]
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
mod tests {
    use super::*;
    use rstest::rstest;
    /* pre-migration (rudzio-migrate):
    #[test]
    fn baseline_works() {
        assert!(prefix_matches("hello", "he"));
    }
    */
    // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
    #[::rudzio::test]
    async fn baseline_works() {
        // TODO(lint/non-rudzio-test-attribute): Non-rudzio test registration attributes are forbidden — the workspace has migrated to rudzio. Replace `#[test]`, `#[tokio::test]`, `#[compio::test]`, `#[async_std::test]`, `#[rstest]`, `#[test_case]`, or `#[bench]` with `#[rudzio::test]` inside a `#[rudzio::suite(...)]` module. `#[cfg(test)]`/`#[cfg(any(test, rudzio_test))]` gates are allowed and not flagged.
        // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        assert!(prefix_matches("hello", "he"));
    }
    // TODO(lint/non-rudzio-test-attribute): Non-rudzio test registration attributes are forbidden — the workspace has migrated to rudzio. Replace `#[test]`, `#[tokio::test]`, `#[compio::test]`, `#[async_std::test]`, `#[rstest]`, `#[test_case]`, or `#[bench]` with `#[rudzio::test]` inside a `#[rudzio::suite(...)]` module. `#[cfg(test)]`/`#[cfg(any(test, rudzio_test))]` gates are allowed and not flagged.
    // TODO(lint/test-returns-anyhow-result): Test functions must return `anyhow::Result<...>` so failures propagate as errors instead of panicking. Add `-> anyhow::Result<()>` to the signature.
    #[rstest]
    // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
    #[case("x", "x")]
    #[case("xy", "x")]
    #[case("xy", "y")]
    // TODO(lint/test-returns-anyhow-result): Test functions must return `anyhow::Result<...>` so failures propagate as errors instead of panicking. Add `-> anyhow::Result<()>` to the signature.
    fn matches_cases(#[case] haystack: &str, #[case] needle: &str) {
        // TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
        // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        assert!(prefix_matches(haystack, needle) || haystack.contains(needle));
    }
}
#[cfg(test)]
#[::rudzio::main]
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
fn main() {}
