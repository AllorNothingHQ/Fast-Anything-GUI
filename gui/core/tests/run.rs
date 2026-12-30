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
    assert!(
        wait(&job, 60, |j| j.text().contains("Ctrl+C Stop")),
        "no live progress:\n{}",
        job.text()
    );
    job.cancel();
    assert!(wait(&job, 60, |j| j.exit_code().is_some()), "still running:\n{}", job.text());
    assert_eq!(job.exit_code(), Some(130), "{}", job.text());
}
