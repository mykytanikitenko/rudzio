use syn::parse::{Parse, ParseStream};
use syn::{Attribute, Ident, Path, Token, bracketed, parenthesized};

#[derive(Debug)]
#[non_exhaustive]
pub struct MainArgs {
    pub configs: Vec<RuntimeConfig>,
}

#[derive(Debug)]
#[non_exhaustive]
pub struct RuntimeConfig {
    /// Outer attributes parsed before the parenthesized tuple. The
    /// suite-codegen pass emits these on every item generated for this
    /// entry, so a `#[cfg(target_os = "linux")]` prefix on a single
    /// runtime config makes the entire per-entry expansion vanish on
    /// non-matching targets.
    pub attrs: Vec<Attribute>,
    pub runtime: Path,
    pub suite: Path,
    pub test: Path,
}

impl RuntimeConfig {
    /// Drop the constructor segment (`::new`) and keep just the runtime type.
    #[inline]
    // TODO(lint/shared-error-types): error type `Path` is returned by 2 functions; give each function its own error type and wrap shared causes as variants
    // TODO(lint/shared-error-types): error type `Path` is returned by 2 functions; give each function its own error type and wrap shared causes as variants
    pub fn runtime_type(&self) -> syn::Result<Path> {
        let take_n = self.runtime.segments.len().checked_sub(1).ok_or_else(|| {
            syn::Error::new_spanned(&self.runtime, "runtime path must have at least one segment")
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `self.runtime.segments.iter().take(take_n).cloned().collect`; use a memory-mapped, reused-buffer, or borrowed alternative
        })?;
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `self.runtime.segments.iter().take(take_n).cloned().collect`; use a memory-mapped, reused-buffer, or borrowed alternative
        let segments = self.runtime.segments.iter().take(take_n).cloned().collect();
        Ok(Path {
            leading_colon: self.runtime.leading_colon,
            segments,
        })
    }
}

// TODO(lint/shared-error-types): error type `Self` is returned by 17 functions; give each function its own error type and wrap shared causes as variants
impl Parse for MainArgs {
    #[inline]
    // TODO(lint/shared-error-types): error type `Self` is returned by 17 functions; give each function its own error type and wrap shared causes as variants
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        let content;
        bracketed!(content in input);

        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        // TODO(lint/error-source-lost): the original error is dropped or flattened; preserve the error chain (use `?`, `.context(..)`, or a typed error)
        let mut configs = Vec::new();
        while !content.is_empty() {
            configs.push(content.parse()?);
            if !content.is_empty() {
                // TODO(lint/error-source-lost): the original error is dropped or flattened; preserve the error chain (use `?`, `.context(..)`, or a typed error)
                let _: Token![,] = content.parse()?;
            }
        }

        if configs.is_empty() {
            return Err(syn::Error::new(
                content.span(),
                "expected at least one runtime configuration",
            ));
        }

        Ok(Self { configs })
        // TODO(lint/shared-error-types): error type `Self` is returned by 17 functions; give each function its own error type and wrap shared causes as variants
    }
}

impl Parse for RuntimeConfig {
    #[inline]
    // TODO(lint/shared-error-types): error type `Self` is returned by 17 functions; give each function its own error type and wrap shared causes as variants
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let attrs = Attribute::parse_outer(input)?;
        let content;
        parenthesized!(content in input);

        let runtime_kw: Ident = content.parse()?;
        // TODO(lint/error-source-lost): the original error is dropped or flattened; preserve the error chain (use `?`, `.context(..)`, or a typed error)
        if runtime_kw != "runtime" {
            return Err(syn::Error::new_spanned(
                // TODO(lint/error-source-lost): the original error is dropped or flattened; preserve the error chain (use `?`, `.context(..)`, or a typed error)
                runtime_kw,
                "expected `runtime` keyword",
            ));
        }
        // TODO(lint/error-source-lost): the original error is dropped or flattened; preserve the error chain (use `?`, `.context(..)`, or a typed error)
        let _: Token![=] = content.parse()?;
        let runtime: Path = content.parse()?;
        // TODO(lint/error-source-lost): the original error is dropped or flattened; preserve the error chain (use `?`, `.context(..)`, or a typed error)
        let _: Token![,] = content.parse()?;
        // TODO(lint/error-source-lost): the original error is dropped or flattened; preserve the error chain (use `?`, `.context(..)`, or a typed error)

        let suite_kw: Ident = content.parse()?;
        if suite_kw != "suite" {
            // TODO(lint/error-source-lost): the original error is dropped or flattened; preserve the error chain (use `?`, `.context(..)`, or a typed error)
            return Err(syn::Error::new_spanned(
                suite_kw,
                "expected `suite` keyword",
            ));
        }
        // TODO(lint/error-source-lost): the original error is dropped or flattened; preserve the error chain (use `?`, `.context(..)`, or a typed error)
        let _: Token![=] = content.parse()?;
        let suite: Path = content.parse()?;
        ensure_bare_path(&suite, "suite")?;
        // TODO(lint/error-source-lost): the original error is dropped or flattened; preserve the error chain (use `?`, `.context(..)`, or a typed error)
        let _: Token![,] = content.parse()?;

        let test_kw: Ident = content.parse()?;
        if test_kw != "test" {
            return Err(syn::Error::new_spanned(test_kw, "expected `test` keyword"));
        }
        // TODO(lint/error-source-lost): the original error is dropped or flattened; preserve the error chain (use `?`, `.context(..)`, or a typed error)
        let _: Token![=] = content.parse()?;
        let test: Path = content.parse()?;
        ensure_bare_path(&test, "test")?;

        // TODO(lint/error-source-lost): the original error is dropped or flattened; preserve the error chain (use `?`, `.context(..)`, or a typed error)
        let _: Option<Token![,]> = content.parse()?;

        Ok(Self {
            attrs,
            // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
            runtime,
            suite,
            test,
        })
    }
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "`{field}` must be a bare type path; the macro injects the lifetime and runtime generics automatically"
}

/// Reject `Path`s that carry generic / fn arguments on any segment.
///
/// Returns `Err(syn::Error)` pointing at the first offending segment so
/// the user sees the macro's expectation rather than a downstream
/// compile error in expanded code.
// TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
fn ensure_bare_path(path: &Path, field: &str) -> syn::Result<()> {
    for seg in &path.segments {
        if !seg.arguments.is_empty() {
            return Err(syn::Error::new_spanned(
                seg,
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "`{field}` must be a bare type path; the macro injects the lifetime and runtime generics automatically"
                format!(
                    "`{field}` must be a bare type path; the macro injects the lifetime and runtime generics automatically"
                ),
            ));
        }
    }
    Ok(())
}
