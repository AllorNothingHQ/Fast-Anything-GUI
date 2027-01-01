//! Runs the tests of the page script. Node is needed anyway: the CLI runs on it.

#[test]
fn page_script() {
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/app.test.mjs");
    let out = std::process::Command::new("node").args(["--test", script]).output().expect("start node");
    assert!(
        out.status.success(),
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}
