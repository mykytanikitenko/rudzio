//! Reproducer: a non-cfg(test) parent module hosts a cfg(test)
//! `mod tests`. Only the inner `mod tests` should be wrapped with
//! `#[rudzio::suite]` — wrapping `outer` would fail the macro's
//! "at least one #[rudzio::test]" assertion in non-test builds
//! and would drag the lib's normal-code module through rudzio's
//! codegen for no reason.
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
pub fn root() -> i32 {
    1
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
}
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
pub mod outer {
    pub fn inner() -> i32 {
        super::root() + 1
    }
    #[cfg(any(test, rudzio_test))]
    #[::rudzio::suite(
        [(
            runtime = ::rudzio::runtime::tokio::Multithread::new,
            suite = ::rudzio::common::context::Suite,
            test = ::rudzio::common::context::Test,
        ),
        ]
    )]
    mod tests {
        use super::*;
        /* pre-migration (rudzio-migrate):
        #[test]
        fn nested() {
            assert_eq!(inner(), 2);
        }
        */
        // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        #[::rudzio::test]
        async fn nested() {
            // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
            assert_eq!(inner(), 2);
        }
    }
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
}
#[cfg(test)]
#[::rudzio::main]
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
fn main() {}
