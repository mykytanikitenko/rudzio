//! `--pub-only` mode: only bare-`pub` fns are rewritten; private and
//! `pub(crate)` fns are left untouched (so the converted signatures
//! cannot trip `clippy::unnecessary_wraps`, which only exempts
//! exported functions). See `.opencode/issues.md` 2026-05-29.

use rs_result_sig_rewrite::transform_with_options;

const INPUT: &str = "\
pub fn public_total() -> u32 {
    1
}

fn private_total() -> u32 {
    2
}

pub(crate) fn crate_total() -> u32 {
    3
}
";

// TODO(lint/non-rudzio-test-attribute): Non-rudzio test registration attributes are forbidden — the workspace has migrated to rudzio. Replace `#[test]`, `#[tokio::test]`, `#[compio::test]`, `#[async_std::test]`, `#[rstest]`, `#[test_case]`, or `#[bench]` with `#[rudzio::test]` inside a `#[rudzio::suite(...)]` module. `#[cfg(test)]`/`#[cfg(any(test, rudzio_test))]` gates are allowed and not flagged.
// TODO(lint/non-rudzio-test-attribute): Non-rudzio test registration attributes are forbidden — the workspace has migrated to rudzio. Replace `#[test]`, `#[tokio::test]`, `#[compio::test]`, `#[async_std::test]`, `#[rstest]`, `#[test_case]`, or `#[bench]` with `#[rudzio::test]` inside a `#[rudzio::suite(...)]` module. `#[cfg(test)]`/`#[cfg(any(test, rudzio_test))]` gates are allowed and not flagged.
// TODO(lint/test-returns-anyhow-result): Test functions must return `anyhow::Result<...>` so failures propagate as errors instead of panicking. Add `-> anyhow::Result<()>` to the signature.
#[test]
// TODO(lint/unwrap-methods): `unwrap`/`expect` panics when the value is `None` or `Err`. Use `.get()`, `?`, or return a `Result` instead.
// TODO(lint/test-returns-anyhow-result): Test functions must return `anyhow::Result<...>` so failures propagate as errors instead of panicking. Add `-> anyhow::Result<()>` to the signature.
fn pub_only_transforms_only_bare_pub() {
    // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
    // TODO(lint/unwrap-methods): `unwrap`/`expect` panics when the value is `None` or `Err`. Use `.get()`, `?`, or return a `Result` instead.
    // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
    let outcome = transform_with_options(INPUT, true).expect("transform must succeed");
    // Only `public_total` converts.
    // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
    assert_eq!(outcome.transformed, 1, "only the bare-pub fn should convert");
    // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
    assert!(
        outcome.new_source.contains("pub fn public_total() -> anyhow::Result<u32>"),
        "public_total must be converted; got:\n{src}",
        src = outcome.new_source,
    );
    // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
    // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
    assert!(
        outcome.new_source.contains("fn private_total() -> u32"),
        "private_total must be left untouched; got:\n{src}",
        src = outcome.new_source,
    );
    // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
    // TODO(lint/non-rudzio-test-attribute): Non-rudzio test registration attributes are forbidden — the workspace has migrated to rudzio. Replace `#[test]`, `#[tokio::test]`, `#[compio::test]`, `#[async_std::test]`, `#[rstest]`, `#[test_case]`, or `#[bench]` with `#[rudzio::test]` inside a `#[rudzio::suite(...)]` module. `#[cfg(test)]`/`#[cfg(any(test, rudzio_test))]` gates are allowed and not flagged.
    assert!(
        // TODO(lint/test-returns-anyhow-result): Test functions must return `anyhow::Result<...>` so failures propagate as errors instead of panicking. Add `-> anyhow::Result<()>` to the signature.
        outcome.new_source.contains("pub(crate) fn crate_total() -> u32"),
        // TODO(lint/unwrap-methods): `unwrap`/`expect` panics when the value is `None` or `Err`. Use `.get()`, `?`, or return a `Result` instead.
        "pub(crate) fn must be left untouched; got:\n{src}",
        // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        src = outcome.new_source,
    );
}

// TODO(lint/non-rudzio-test-attribute): Non-rudzio test registration attributes are forbidden — the workspace has migrated to rudzio. Replace `#[test]`, `#[tokio::test]`, `#[compio::test]`, `#[async_std::test]`, `#[rstest]`, `#[test_case]`, or `#[bench]` with `#[rudzio::test]` inside a `#[rudzio::suite(...)]` module. `#[cfg(test)]`/`#[cfg(any(test, rudzio_test))]` gates are allowed and not flagged.
#[test]
// TODO(lint/test-returns-anyhow-result): Test functions must return `anyhow::Result<...>` so failures propagate as errors instead of panicking. Add `-> anyhow::Result<()>` to the signature.
fn default_mode_transforms_all_three() {
    // TODO(lint/unwrap-methods): `unwrap`/`expect` panics when the value is `None` or `Err`. Use `.get()`, `?`, or return a `Result` instead.
    let outcome = transform_with_options(INPUT, false).expect("transform must succeed");
    // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
    assert_eq!(
        outcome.transformed, 3,
        "default (pub_only=false) converts every non-skipped fn",
    );
}
