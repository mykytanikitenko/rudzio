//! Proc-macro entry points.
//!
//! Rust requires every `#[proc_macro_*]` function to live at the crate
//! root of a `proc-macro = true` crate. Bodies in this file therefore
//! exist only to forward into [`rudzio_macro_internals`] across the
//! `proc_macro::TokenStream` boundary — they must stay one-line
//! forwarders. Add new logic to `rudzio-macro-internals`, never here.

use proc_macro::TokenStream;

use rudzio_macro_internals::{main_codegen, proc_macro_env_codegen, suite_codegen};
#[inline]
#[proc_macro_attribute]
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
pub fn main(args: TokenStream, input: TokenStream) -> TokenStream {
    match main_codegen::expand(args.into(), input.into()) {
        Ok(ts) => ts.into(),
        Err(error) => error.into_compile_error().into(),
    }
}

// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
#[inline]
#[proc_macro_attribute]
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
pub fn suite(args: TokenStream, input: TokenStream) -> TokenStream {
    match suite_codegen::expand_entry(args.into(), input.into()) {
        Ok(ts) => ts.into(),
        Err(error) => error.into_compile_error().into(),
    }
    // TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
}

#[inline]
#[proc_macro_attribute]
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
pub fn test(args: TokenStream, input: TokenStream) -> TokenStream {
    let args_ts = args.into();
    match suite_codegen::expand_test_attr(&args_ts, input.into()) {
        Ok(ts) => ts.into(),
        Err(error) => error.into_compile_error().into(),
    }
}

/// Internal helper: reads the env var named by `input` (a string
/// literal) via `std::env::var` at expansion time and emits the value
/// as a string literal. Used by rudzio's own tests to verify that
/// `cargo:rustc-env=CARGO_MANIFEST_DIR=<override>` directives in a
/// bridge `build.rs` reach proc-macros (which read env via
/// `std::env::var` rather than the `env!` mechanism that bakes values
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
/// in at rustc compile time).
///
/// Not a stability guarantee — `#[doc(hidden)]` and underscore-prefixed.
#[doc(hidden)]
#[inline]
#[proc_macro]
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
pub fn __proc_macro_env(input: TokenStream) -> TokenStream {
    match proc_macro_env_codegen::expand(input.into()) {
        Ok(ts) => ts.into(),
        Err(error) => error.into_compile_error().into(),
    }
}

// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
/// Internal function-like macro invoked by the hidden
/// `__rudzio_register_test!` macro that `#[rudzio::suite]` emits inside a
/// module with `macro_rules!`-generated tests. Registers one concrete
/// `#[rudzio::test]` fn against one `(runtime, suite)` configuration.
/// `#[doc(hidden)]` and underscore-prefixed; not a stability guarantee.
#[doc(hidden)]
#[inline]
#[proc_macro]
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
pub fn __register_test(input: TokenStream) -> TokenStream {
    match suite_codegen::expand_register_test(input.into()) {
        Ok(ts) => ts.into(),
        Err(error) => error.into_compile_error().into(),
    }
}
