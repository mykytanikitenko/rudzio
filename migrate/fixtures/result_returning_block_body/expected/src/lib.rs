// TODO(lint/shared-error-types): error type `ParseIntError` is returned by 4 functions; give each function its own error type and wrap shared causes as variants
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
// TODO(lint/shared-error-types): error type `ParseIntError` is returned by 4 functions; give each function its own error type and wrap shared causes as variants
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
pub fn parse_u8(s: &str) -> Result<u8, std::num::ParseIntError> {
    s.parse()
}
#[cfg(any(test, rudzio_test))]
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
    fn parses_via_block_body() -> Result<(), std::num::ParseIntError> {
        {
            let n = parse_u8("42")?;
            assert_eq!(n, 42);
            Ok(())
        }
    }
    */
    #[::rudzio::test]
    // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
    async fn parses_via_block_body() -> Result<(), std::num::ParseIntError> {
        {
            let n = parse_u8("42")?;
            // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
            assert_eq!(n, 42);
            Ok(())
        }
    // TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
    }
}
#[cfg(test)]
#[::rudzio::main]
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
fn main() {}
