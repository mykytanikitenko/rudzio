//! A minimal reproduction of the `ambassador::delegate_to_remote_methods`
//! shape: an `impl` block with a bodyless fn signature. syn parses
//! the item as `ImplItem::Verbatim(TokenStream)` as a fallback;
//! prettyplease::unparse then panics when it reaches it.
//!
//! The tool's `catch_unwind` around `prettyplease::unparse` must turn
//! that into a specific warning and leave this file untouched
//! (post-migration content byte-identical to pre-migration).
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
// TODO(lint/no-suppressions): Lint suppression via `#[allow(..)]`/`#[expect(..)]` (direct or wrapped in `cfg_attr`) is forbidden. Fix the underlying issue instead of suppressing the lint.
pub struct MockGenerator;
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
// TODO(lint/no-suppressions): Lint suppression via `#[allow(..)]`/`#[expect(..)]` (direct or wrapped in `cfg_attr`) is forbidden. Fix the underlying issue instead of suppressing the lint.
#[allow(dead_code)]
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
impl std::sync::Arc<MockGenerator> {
    fn as_ref(&self) -> &MockGenerator;
}
#[cfg(any(test, rudzio_test))]
#[::rudzio::suite(
    [(
        runtime = ::rudzio::runtime::tokio::Multithread::new,
        suite = ::rudzio::common::context::Suite,
        test = ::rudzio::common::context::Test,
    // TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
    ),
    ]
)]
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
mod tests {
    /* pre-migration (rudzio-migrate):
    #[test]
    fn trivial() {
        assert!(true);
    // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
    }
    */
    #[::rudzio::test]
    async fn trivial() {
        // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        // TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
        assert!(true);
    }
}
#[cfg(test)]
#[::rudzio::main]
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
fn main() {}
