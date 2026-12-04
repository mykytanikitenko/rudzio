// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("hello, {name}")`; use a memory-mapped, reused-buffer, or borrowed alternative
pub fn greet(name: &str) -> String {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("hello, {name}")`; use a memory-mapped, reused-buffer, or borrowed alternative
    format!("hello, {name}")
}
