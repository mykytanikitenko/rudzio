fn todo_fn() -> anyhow::Result<()> {
    // TODO(rs-cleanup): panic_macros at line 2 — review and replace with Result-propagating equivalent
    // TODO(lint/panic-macros): `unimplemented!` panics or aborts the program. Return a `Result` and propagate the error with `?` instead.
    // TODO(lint/panic-macros): `unimplemented!` panics or aborts the program. Return a `Result` and propagate the error with `?` instead.
    unimplemented!();
    Ok(())
}
