use integration_file::greet;
// TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
// TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
fn expected_prefix() -> &'static str {
    "hello, "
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
    #[tokio::test]
    async fn greets_alice() {
        let out = greet("alice");
        assert!(out.starts_with(expected_prefix()));
        assert!(out.contains("alice"));
    }
    */
    #[::rudzio::test]
    async fn greets_alice() {
        // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        let out = greet("alice");
        // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        assert!(out.starts_with(expected_prefix()));
        // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        assert!(out.contains("alice"));
    }
    /* pre-migration (rudzio-migrate):
    #[test]
    fn greets_bob_synchronously() {
        assert_eq!(greet("bob"), "hello, bob");
    }
    // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
    */
    #[::rudzio::test]
    async fn greets_bob_synchronously() {
        // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        assert_eq!(greet("bob"), "hello, bob");
    }
}
#[::rudzio::main]
fn main() {}
