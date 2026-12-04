use tests_subdir_layout::shout;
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
    fn shouts_loud() {
        assert_eq!(shout("hi"), "HI");
    }
    */
    #[::rudzio::test]
    async fn shouts_loud() {
        // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        assert_eq!(shout("hi"), "HI");
    }
    /* pre-migration (rudzio-migrate):
    #[test]
    fn shouts_empty() {
        assert_eq!(shout(""), "");
    }
    */
    #[::rudzio::test]
    // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
    async fn shouts_empty() {
        // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        assert_eq!(shout(""), "");
    }
}
