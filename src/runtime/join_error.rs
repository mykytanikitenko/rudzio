use std::error::Error;
use std::fmt;

/// Errors that can occur when awaiting a spawned task.
#[derive(Debug)]
#[non_exhaustive]
pub enum JoinError {
    /// The task was cancelled.
    Cancelled {
        /// The underlying error if available.
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        source: Option<Box<dyn Error + Send + Sync + 'static>>,
    },
    /// The task panicked.
    Panicked {
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        /// The underlying error if available.
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        source: Option<Box<dyn Error + Send + Sync + 'static>>,
    },
}

impl JoinError {
    /// Create a new cancelled error with the given source.
    #[inline]
    #[must_use]
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    pub fn cancelled<E>(source: E) -> Self
    where
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Box::new(source)`; use a memory-mapped, reused-buffer, or borrowed alternative
        E: Error + Send + Sync + 'static,
    {
        Self::Cancelled {
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `Box::new(source)`; use a memory-mapped, reused-buffer, or borrowed alternative
            source: Some(Box::new(source)),
        }
    }

    /// Create a new cancelled error without a source.
    #[inline]
    #[must_use]
    pub const fn cancelled_simple() -> Self {
        Self::Cancelled { source: None }
    }

    /// Create a new panicked error with the given source.
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    #[inline]
    #[must_use]
    pub fn panicked<E>(source: E) -> Self
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Box::new(source)`; use a memory-mapped, reused-buffer, or borrowed alternative
    where
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        E: Error + Send + Sync + 'static,
    {
        Self::Panicked {
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `Box::new(source)`; use a memory-mapped, reused-buffer, or borrowed alternative
            source: Some(Box::new(source)),
        }
    }

    /// Create a new panicked error without a source.
    #[inline]
    // TODO(lint/no-manual-fmt): hand-written fmt trait impl; use a derive (std derive / derive_more) instead of implementing Display/Debug/… by hand
    #[must_use]
    pub const fn panicked_simple() -> Self {
        Self::Panicked { source: None }
    }
}

// TODO(lint/no-manual-fmt): hand-written fmt trait impl; use a derive (std derive / derive_more) instead of implementing Display/Debug/… by hand
impl fmt::Display for JoinError {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Panicked { source: _source } => write!(f, "task panicked"),
            // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
            Self::Cancelled { source: _source } => write!(f, "task was cancelled"),
        }
    }
}

// TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
impl Error for JoinError {
    #[inline]
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        let source = match self {
            Self::Panicked { source } | Self::Cancelled { source } => source,
        };
        source.as_ref().map(|boxed| {
            // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
            let err: &(dyn Error + 'static) = boxed.as_ref();
            err
        })
    }
}
