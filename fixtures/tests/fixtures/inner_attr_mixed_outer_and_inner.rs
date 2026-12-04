//! Bug #15 defensive: outer attribute on the mod (`#[cfg(any(...))]`
//! placed before `#[rudzio::suite]`) PLUS an inner attribute inside
//! the mod body — the macro must partition them by `attr.style`,
//! emitting the outer one in front of the regenerated `mod` block
//! and the inner one INSIDE the regenerated body.

use rudzio::common::context::Test;

#[cfg(unix)]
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

    use super::Test;

    #[rudzio::test]
    fn mixed_outer_and_inner_attrs_compile(_ctx: &Test) -> anyhow::Result<()> {
        Ok(())
    }
}

#[rudzio::main]
fn main() {}
