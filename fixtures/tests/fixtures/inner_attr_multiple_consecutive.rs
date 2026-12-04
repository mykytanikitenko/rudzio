//! Bug #15 defensive: multiple consecutive inner attributes at the
//! top of a `#[rudzio::suite]`-annotated mod must ALL survive macro
//! expansion. The partition logic must handle a sequence, not just a
//! single attribute.

use rudzio::common::context::Test;

#[rudzio::suite([
    (
        runtime = rudzio::runtime::tokio::Multithread::new,
        suite = rudzio::common::context::Suite,
        test = rudzio::common::context::Test,
    ),
])]
mod tests {
    // TODO(lint/no-suppressions): Lint suppression via `#[allow(..)]`/`#[expect(..)]` (direct or wrapped in `cfg_attr`) is forbidden. Fix the underlying issue instead of suppressing the lint.
    // TODO(lint/no-suppressions): Lint suppression via `#[allow(..)]`/`#[expect(..)]` (direct or wrapped in `cfg_attr`) is forbidden. Fix the underlying issue instead of suppressing the lint.
    #![allow(clippy::pedantic)]
    // TODO(lint/no-suppressions): Lint suppression via `#[allow(..)]`/`#[expect(..)]` (direct or wrapped in `cfg_attr`) is forbidden. Fix the underlying issue instead of suppressing the lint.
    #![allow(clippy::unwrap_used)]
    // TODO(lint/no-suppressions): Lint suppression via `#[allow(..)]`/`#[expect(..)]` (direct or wrapped in `cfg_attr`) is forbidden. Fix the underlying issue instead of suppressing the lint.
    #![warn(clippy::nursery)]
    //! Followed by an inner doc comment to mix attribute kinds.

    use super::Test;

    #[rudzio::test]
    fn multiple_inner_attrs_do_not_break_compilation(_ctx: &Test) -> anyhow::Result<()> {
        Ok(())
    }
}

#[rudzio::main]
fn main() {}
