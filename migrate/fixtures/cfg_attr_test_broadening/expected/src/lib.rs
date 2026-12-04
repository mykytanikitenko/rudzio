#[cfg_attr(any(test, rudzio_test), derive(Debug, Clone))]
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
pub struct Widget {
    pub size: u32,
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
}
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
pub struct Gadget {
    pub name: String,
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
}
// TODO(lint/no-new): construct through `TryFrom` (fallible) or `From` (infallible) so construction one conventional entry point
#[cfg_attr(any(test, rudzio_test), derive(PartialEq))]
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
impl Gadget {
    // TODO(lint/no-new): construct through `TryFrom` (fallible) or `From` (infallible) so construction one conventional entry point
    pub fn new(name: String) -> Self {
        Self { name }
    }
}
#[cfg(any(test, rudzio_test))]
#[::rudzio::suite(
    [(
        runtime = ::rudzio::runtime::tokio::Multithread::new,
        suite = ::rudzio::common::context::Suite,
        // TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
        test = ::rudzio::common::context::Test,
    ),
    ]
)]
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
mod tests {
    use super::*;
    /* pre-migration (rudzio-migrate):
    #[test]
    fn widget_has_size() {
        let w = Widget { size: 42 };
        assert_eq!(w.size, 42);
    // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
    }
    */
    #[::rudzio::test]
    async fn widget_has_size() {
        let w = Widget { size: 42 };
        // TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
        // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        assert_eq!(w.size, 42);
    }
}
#[cfg(test)]
#[::rudzio::main]
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
fn main() {}
