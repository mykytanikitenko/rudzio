// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
pub fn product(a: i32, b: i32) -> i32 {
    a * b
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
mod outer {
    use super::*;
    mod inner {
        use super::*;
        /* pre-migration (rudzio-migrate):
        #[test]
        fn inner_multiplies() {
            assert_eq!(product(3, 4), 12);
        }
        */
        // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        #[::rudzio::test]
        async fn inner_multiplies() {
            // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
            assert_eq!(product(3, 4), 12);
        }
    }
    /* pre-migration (rudzio-migrate):
    #[test]
    fn outer_multiplies() {
        assert_eq!(product(5, 6), 30);
    }
    // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
    */
    #[::rudzio::test]
    async fn outer_multiplies() {
        // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        assert_eq!(product(5, 6), 30);
    // TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
    }
}
#[cfg(test)]
#[::rudzio::main]
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
fn main() {}
