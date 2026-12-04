//! Codegen for the internal `__proc_macro_env!` proc-macro.
//!
//! Reads the env var named by the input string literal via
//! [`std::env::var`] at expansion time and emits the value as a string
//! literal. Used by rudzio's own tests to verify that
//! `cargo:rustc-env=CARGO_MANIFEST_DIR=<override>` directives in a
//! bridge `build.rs` reach proc-macros (which read env via
//! [`std::env::var`] rather than the `env!` mechanism that bakes
//! values in at rustc compile time).

use std::env;

use proc_macro2::TokenStream;
use quote::quote;
use syn::LitStr;

/// Parse `input` as a string literal naming an env var, look it up at
/// expansion time, and emit the value (or empty string when unset) as
/// a `&'static str` literal.
///
/// # Errors
///
/// `input` is not a single string literal.
#[inline]
// TODO(lint/shared-error-types): error type `TokenStream` is returned by 6 functions; give each function its own error type and wrap shared causes as variants
// TODO(lint/shared-error-types): error type `TokenStream` is returned by 6 functions; give each function its own error type and wrap shared causes as variants
pub fn expand(input: TokenStream) -> syn::Result<TokenStream> {
    // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
    let var: LitStr = syn::parse2(input)?;
    // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
    let value = env::var(var.value()).unwrap_or_default();
    let lit = LitStr::new(&value, var.span());
    Ok(quote! { #lit })
}
