//! A job streams the terminal output live and stops cleanly, as Ctrl+C does.
use fa_gui_core::{Job, cli_path};
use std::time::{Duration, Instant};

fn wait(job: &Job, seconds: u64, done: impl Fn(&Job) -> bool) -> bool {
    let end = Instant::now() + Duration::from_secs(seconds);
    while Instant::now() < end {
        if done(job) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    false
}

#[test]
fn shows_output_and_exit_code() {
    let cli = cli_path().expect("built CLI");
    let job = Job::cli(&cli, &["--version".into()], None).expect("start");
    assert!(wait(&job, 30, |j| j.exit_code().is_some()), "{}", job.text());
    assert_eq!(job.exit_code(), Some(0));
    assert!(job.text().contains("4.0.1"), "{}", job.text());
}

#[test]
fn shows_progress_and_cancels() {
    let cli = cli_path().expect("built CLI");
    let job = Job::cli(&cli, &["demo".into(), "speed".into()], None).expect("start");
    assert!(wait(&job, 60, |j| j.text().contains("Ctrl+C Stop")), "no live progress:\n{}", job.text());
    job.cancel();
    assert!(wait(&job, 60, |j| j.exit_code().is_some()), "still running:\n{}", job.text());
    assert_eq!(job.exit_code(), Some(130), "{}", job.text());
}

/// Machine-readable output must survive the terminal: far longer than the
/// screen, and lines much wider than it.
#[test]
fn keeps_long_lines_whole() {
    let cli = cli_path().expect("built CLI");
    let job = Job::cli(&cli, &["--help".into(), "--json".into()], None).expect("start");
    assert!(wait(&job, 30, |j| j.exit_code().is_some()));
    let text = job.text();
    let parsed: serde_json::Value =
        serde_json::from_str(&text).unwrap_or_else(|e| panic!("{e}:\n{}", &text[..text.len().min(600)]));
    assert_eq!(parsed["version"], "4.0.1");
}

/// The same for a long run of short lines, which scrolls off the screen.
#[test]
fn keeps_every_line_of_long_output() {
    let cli = cli_path().expect("built CLI");
    let job = Job::cli(&cli, &["--help".into()], None).expect("start");
    assert!(wait(&job, 30, |j| j.exit_code().is_some()));
    let optimize = Job::cli(&cli, &["optimize".into(), "--help".into()], None).expect("start");
    assert!(wait(&optimize, 30, |j| j.exit_code().is_some()));
    let text = optimize.text();
    assert!(text.lines().count() > 60, "{text}");
    assert!(text.contains("Usage") && text.contains("--json"), "{text}");
}

/// Cancel in the middle of the measured runs, not only at startup.
#[test]
fn cancels_during_the_work() {
    let cli = cli_path().expect("built CLI");
    let examples = cli.parent().and_then(|p| p.parent()).expect("repo").join("examples/ts-invoices");
    let copy = std::env::temp_dir().join(format!("fa-gui-cancel-{}", std::process::id()));
    std::fs::create_dir_all(&copy).expect("folder");
    for entry in std::fs::read_dir(examples).expect("example").flatten() {
        if entry.path().is_file() {
            std::fs::copy(entry.path(), copy.join(entry.file_name())).expect("copy");
        }
    }
    let job = Job::cli(&cli, &["go".into(), "--native".into()], Some(&copy)).expect("start");
    assert!(wait(&job, 90, |j| j.text().contains("Benchmark")), "never benchmarked:\n{}", job.text());
    job.cancel();
    assert!(wait(&job, 60, |j| j.exit_code().is_some()), "still running:\n{}", job.text());
    assert_eq!(job.exit_code(), Some(130), "{}", job.text());
    let _ = std::fs::remove_dir_all(&copy);
}
