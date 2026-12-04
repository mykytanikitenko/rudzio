//! Reproducer: mod tests carries extra outer attrs between
//! `#[cfg(test)]` and the `mod` keyword. The migrator must place
//! `#[rudzio::suite(...)]` between cfg(test) and the `mod` keyword
//! (or immediately before `mod`) so that cfg(test) gates the macro
//! expansion and any later attrs still apply to the expanded code.
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
pub fn add(a: i32, b: i32) -> i32 {
    a + b
}
// TODO(lint/no-suppressions): Lint suppression via `#[allow(..)]`/`#[expect(..)]` (direct or wrapped in `cfg_attr`) is forbidden. Fix the underlying issue instead of suppressing the lint.
#[cfg(any(test, rudzio_test))]
// TODO(lint/no-suppressions): Lint suppression via `#[allow(..)]`/`#[expect(..)]` (direct or wrapped in `cfg_attr`) is forbidden. Fix the underlying issue instead of suppressing the lint.
#[expect(clippy::panic_in_result_fn, reason = "assertions panic by design")]
#[::rudzio::suite(
    [(
        runtime = ::rudzio::runtime::tokio::Multithread::new,
        suite = ::rudzio::common::context::Suite,
        test = ::rudzio::common::context::Test,
    ),
    // TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
    ]
)]
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
mod tests {
    use super::*;
    /* pre-migration (rudzio-migrate):
    #[test]
    fn sums_correctly() {
        assert_eq!(add(1, 2), 3);
    }
    // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
    */
    #[::rudzio::test]
    async fn sums_correctly() {
        // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        assert_eq!(add(1, 2), 3);
    // TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
    }
}
#[cfg(test)]
#[::rudzio::main]
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
fn main() {}
