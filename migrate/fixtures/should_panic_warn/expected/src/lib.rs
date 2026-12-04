#[cfg(any(test, rudzio_test))]
#[::rudzio::suite(
    [(
        runtime = ::rudzio::runtime::tokio::Multithread::new,
        suite = ::rudzio::common::context::Suite,
        test = ::rudzio::common::context::Test,
    ),
    ]
)]
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
mod tests {
    /* pre-migration (rudzio-migrate):
    #[test]
    #[should_panic]
    fn panics_as_expected() {
        panic!("expected");
    }
    */
    #[::rudzio::test]
    async fn panics_as_expected() {
        // TODO(lint/panic-macros): `panic!` panics or aborts the program. Return a `Result` and propagate the error with `?` instead.
        panic!("expected");
    }
    /* pre-migration (rudzio-migrate):
    #[test]
    fn ordinary_ok() {
        assert!(true);
    }
    */
    #[::rudzio::test]
    async fn ordinary_ok() {
        // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        assert!(true);
    }
}
#[cfg(test)]
#[::rudzio::main]
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
fn main() {}
