//! ndjson conversion tests for no-default-impls.

use rudzio::common::context::{Suite, Test};
use rudzio::runtime::tokio::Multithread;

#[path = "../src/hit.rs"]
mod hit;

#[rudzio::main]
fn main() {}

#[rudzio::suite([
    (runtime = Multithread::new, suite = Suite, test = Test),
])]
mod tests {
    use std::path::PathBuf;

    use super::Test;
    use super::hit::{Hit, HitKind, to_findings};

    #[rudzio::test]
    async fn derive_and_manual_serialize_full_shape(_ctx: &Test) -> anyhow::Result<()> {
        let hits = [
            Hit { path: PathBuf::from("src/a.rs"), line: 3, kind: HitKind::Derive },
            Hit { path: PathBuf::from("src/b.rs"), line: 9, kind: HitKind::ManualImpl("Foo".to_owned()) },
        ];
        let lines: Vec<String> = to_findings(&hits)?
            .iter()
            .map(|f| f.to_line())
            .collect::<Result<_, _>>()?;
        anyhow::ensure!(lines == [
            r#"{"file":"src/a.rs","line":3,"ruleId":"no-default-impls","message":"`#[derive(Default)]` — drop the derive and add an explicit `empty()` / `new(...)` constructor; if it's an enum, callers pick a variant explicitly."}"#,
            r#"{"file":"src/b.rs","line":9,"ruleId":"no-default-impls","message":"manual `impl Default for Foo` — remove and replace with explicit `empty()` / `new(...)` constructor."}"#,
        ]);
        Ok(())
    }

    #[rudzio::test]
    async fn zero_line_hit_errors(_ctx: &Test) -> anyhow::Result<()> {
        let hits = [Hit { path: PathBuf::from("a.rs"), line: 0, kind: HitKind::Derive }];
        anyhow::ensure!(to_findings(&hits).is_err());
        Ok(())
    }
}
