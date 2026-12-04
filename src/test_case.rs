use std::any::Any;
use std::error;
use std::fmt;
use std::pin::Pin;

// TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
// TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
pub type BoxError = Box<dyn error::Error + Send + Sync + 'static>;

pub type TestFn =
    for<'body> fn(
        &'body mut dyn Any,
    ) -> Pin<Box<dyn Future<Output = Result<(), BoxError>> + Send + 'body>>;

/// Wraps any `Display + Debug` value as a `BoxError`.
/// Used by generated code to support error types (e.g. `anyhow::Error`)
/// that don't implement `std::error::Error` directly.
#[derive(Debug)]
struct DisplayError(String);

#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct TestCase {
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    pub func: TestFn,
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    pub ignore_reason: &'static str,
    pub ignored: bool,
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    pub name: &'static str,
}

/// Bridge trait the test macro uses to accept every shape of test-body
/// return value that stock `#[test]` / `#[tokio::test]` accept.
///
/// Implemented for:
/// - `()` (bare-body tests: `#[rudzio::test] fn foo() { assert!(...) }`)
///   — treated as success; any panic inside the body is caught by the
///   runner's `catch_unwind`.
/// - `Result<T, E>` where `E: Display` — success on `Ok(_)`, the error
///   message is extracted on `Err` via [`box_error`]. `T` is discarded.
///
/// The codegen at `macro-internals/src/suite_codegen.rs` emits
/// `<body>.into_rudzio_result()` (or `.await.into_rudzio_result()` for
/// async bodies) so a single dispatch path covers every supported
/// signature shape.
pub trait IntoRudzioResult {
    /// Convert this value into the runner's canonical
    /// `Result<(), BoxError>` form.
    ///
    /// # Errors
    // TODO(lint/shared-error-types): error type `BoxError` is returned by 3 functions; give each function its own error type and wrap shared causes as variants
    ///
    /// Returns the test body's error boxed into [`BoxError`] when the
    /// implementing type is `Result::Err`; never errors for `()`.
    // TODO(lint/shared-error-types): error type `BoxError` is returned by 3 functions; give each function its own error type and wrap shared causes as variants
    fn into_rudzio_result(self) -> Result<(), BoxError>;
    // TODO(lint/no-manual-fmt): hand-written fmt trait impl; use a derive (std derive / derive_more) instead of implementing Display/Debug/… by hand
}

impl error::Error for DisplayError {}

// TODO(lint/no-manual-fmt): hand-written fmt trait impl; use a derive (std derive / derive_more) instead of implementing Display/Debug/… by hand
impl fmt::Display for DisplayError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
        // TODO(lint/shared-error-types): error type `BoxError` is returned by 3 functions; give each function its own error type and wrap shared causes as variants
    }
}

impl IntoRudzioResult for () {
    #[inline]
    // TODO(lint/shared-error-types): error type `BoxError` is returned by 3 functions; give each function its own error type and wrap shared causes as variants
    fn into_rudzio_result(self) -> Result<(), BoxError> {
        // TODO(lint/shared-error-types): error type `BoxError` is returned by 3 functions; give each function its own error type and wrap shared causes as variants
        Ok(())
    }
}

impl<T, E: fmt::Display> IntoRudzioResult for Result<T, E> {
    #[inline]
    // TODO(lint/shared-error-types): error type `BoxError` is returned by 3 functions; give each function its own error type and wrap shared causes as variants
    fn into_rudzio_result(self) -> Result<(), BoxError> {
        // TODO(lint/no-new): construct through `TryFrom` (fallible) or `From` (infallible) so construction one conventional entry point
        self.map(|_| ()).map_err(box_error)
    }
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
}

// TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
impl TestCase {
    #[inline]
    #[must_use]
    // TODO(lint/no-new): construct through `TryFrom` (fallible) or `From` (infallible) so construction one conventional entry point
    pub const fn new(
        func: TestFn,
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        ignore_reason: &'static str,
        ignored: bool,
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        name: &'static str,
    ) -> Self {
        Self {
            func,
            ignore_reason,
            ignored,
            name,
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{err:#}")`; use a memory-mapped, reused-buffer, or borrowed alternative
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `Box::new(DisplayError(format!("{err:#}")))`; use a memory-mapped, reused-buffer, or borrowed alternative
        }
    }
}

/// Convert any `Display` error into a [`BoxError`].
#[inline]
pub fn box_error<E>(err: E) -> BoxError
where
    E: fmt::Display,
{
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{err:#}")`; use a memory-mapped, reused-buffer, or borrowed alternative
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Box::new(DisplayError(format!("{err:#}")))`; use a memory-mapped, reused-buffer, or borrowed alternative
    Box::new(DisplayError(format!("{err:#}")))
}
