//! One CLI run inside a pseudo-terminal. The CLI then behaves as in a real
//! terminal: live progress, colors, the keyboard menu and a clean Ctrl+C.

use anyhow::{Context, Result};
use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};
use serde::Serialize;
use std::io::{Read, Write};
use std::num::NonZeroU16;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

const ROWS: u16 = 50;
const COLS: u16 = 110;
const SCROLLBACK: usize = 20_000;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Span {
    pub text: String,
    /// Red, green and blue, or the default text color.
    pub color: Option<(u8, u8, u8)>,
    pub bold: bool,
}

pub type Line = Vec<Span>;

/// A parent can start this program with Ctrl+C switched off, and children
/// inherit that. `cancel` would then do nothing, so switch it on again.
#[cfg(windows)]
#[allow(unsafe_code)]
fn allow_ctrl_c() {
    // SAFETY: a null handler with `FALSE` only clears the process's "ignore
    // Ctrl+C" flag.
    unsafe { windows_sys::Win32::System::Console::SetConsoleCtrlHandler(None, 0) };
}

#[cfg(not(windows))]
fn allow_ctrl_c() {}

/// The built `dist/cli.js`: `FAST_ANYTHING_CLI`, or found above the program or
/// the current folder.
pub fn cli_path() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("FAST_ANYTHING_CLI") {
        return Some(path.into());
    }
    let starts = [
        std::env::current_exe().ok(),
        std::env::current_dir().ok(),
        cfg!(debug_assertions).then(|| PathBuf::from(env!("CARGO_MANIFEST_DIR"))),
    ];
    starts
        .into_iter()
        .flatten()
        .find_map(|start| start.ancestors().map(|dir| dir.join("dist/cli.js")).find(|cli| cli.is_file()))
}

/// A panic in another thread must not hide the output collected so far.
fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

type Shared<T> = Arc<Mutex<T>>;

fn nonzero(n: u16) -> NonZeroU16 {
    NonZeroU16::new(n).unwrap_or(NonZeroU16::MIN)
}

pub struct Job {
    screen: Shared<vt100::Parser>,
    input: Shared<Box<dyn Write + Send>>,
    exit: Shared<Option<u32>>,
    revision: Arc<AtomicU64>,
    killer: Mutex<Box<dyn ChildKiller + Send + Sync>>,
    _master: Mutex<Box<dyn MasterPty + Send>>,
}

impl std::fmt::Debug for Job {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Job").field("exit", &self.exit_code()).finish_non_exhaustive()
    }
}

impl Job {
    pub fn cli(cli: &Path, args: &[String], cwd: Option<&Path>) -> Result<Self> {
        let pty = native_pty_system().openpty(PtySize { rows: ROWS, cols: COLS, pixel_width: 0, pixel_height: 0 })?;
        let mut command = CommandBuilder::new("node");
        command.arg(cli);
        command.args(args);
        // Pictures made of terminal graphics codes cannot be shown in the GUI.
        command.env("FAST_ANYTHING_LOGO", "plain");
        command.env("TERM", "xterm-256color");
        command.env("COLORTERM", "truecolor");
        if let Some(dir) = cwd.map(Path::to_path_buf).or_else(|| std::env::current_dir().ok()) {
            command.cwd(dir);
        }
        allow_ctrl_c();
        let mut child = pty.slave.spawn_command(command).context("Start node")?;
        drop(pty.slave);

        let screen = Arc::new(Mutex::new(vt100::Parser::new(nonzero(ROWS), nonzero(COLS), SCROLLBACK)));
        let input: Shared<Box<dyn Write + Send>> = Arc::new(Mutex::new(pty.master.take_writer()?));
        let exit = Arc::new(Mutex::new(None));
        let killer = child.clone_killer();
        let last_output = Arc::new(Mutex::new(Instant::now()));

        let revision = Arc::new(AtomicU64::new(0));
        let changes = revision.clone();
        let mut reader = pty.master.try_clone_reader()?;
        let (to_screen, reply, seen) = (screen.clone(), input.clone(), last_output.clone());
        std::thread::spawn(move || {
            let mut buffer = [0; 8192];
            while let Ok(read @ 1..) = reader.read(&mut buffer) {
                let bytes = &buffer[..read];
                lock(&to_screen).process(bytes);
                changes.fetch_add(1, Ordering::Release);
                *lock(&seen) = Instant::now();
                // Windows asks where the cursor is and waits for the answer.
                if bytes.windows(4).any(|w| w == b"\x1b[6n") {
                    let mut out = lock(&reply);
                    let _ = out.write_all(b"\x1b[1;1R").and_then(|()| out.flush());
                }
            }
        });

        let done = exit.clone();
        std::thread::spawn(move || {
            let code = child.wait().map_or(1, |status| status.exit_code());
            // The terminal can deliver the last lines after the process ends.
            let ended = Instant::now();
            while lock(&last_output).elapsed() < Duration::from_millis(300) && ended.elapsed() < Duration::from_secs(3)
            {
                std::thread::sleep(Duration::from_millis(50));
            }
            *lock(&done) = Some(code);
        });

        Ok(Self { screen, input, exit, revision, killer: Mutex::new(killer), _master: Mutex::new(pty.master) })
    }

    /// `None` while the command runs. 0 success, 1 error, 3 no verified change
    /// or a limit not met, 130 cancelled.
    pub fn exit_code(&self) -> Option<u32> {
        *lock(&self.exit)
    }

    /// Grows with each piece of output, so a viewer can skip unchanged screens.
    pub fn revision(&self) -> u64 {
        self.revision.load(Ordering::Acquire)
    }

    /// Keys typed by the user, for the interactive menu and prompts.
    pub fn send(&self, keys: &str) -> Result<()> {
        let mut input = lock(&self.input);
        input.write_all(keys.as_bytes())?;
        input.flush()?;
        Ok(())
    }

    /// Ctrl+C, so the CLI removes its private copies before it stops.
    pub fn cancel(&self) {
        let _ = self.send("\x03");
    }

    /// Force the process to end. Use only when `cancel` did not work.
    pub fn kill(&self) {
        let _ = lock(&self.killer).kill();
    }

    pub fn lines(&self) -> Vec<Line> {
        let mut parser = lock(&self.screen);
        let screen = parser.screen_mut();
        screen.set_scrollback(usize::MAX);
        let history = screen.scrollback();
        let mut lines: Vec<Line> = Vec::with_capacity(history + usize::from(ROWS));
        // A row that the terminal wrapped continues the line above it, so long
        // lines such as JSON and suggested commands stay whole when copied.
        let mut joined = false;
        let mut push = |screen: &vt100::Screen, r: u16| {
            let cells = row(screen, r, screen.row_wrapped(r));
            match lines.last_mut() {
                Some(line) if joined => line.extend(cells),
                _ => lines.push(cells),
            }
            joined = screen.row_wrapped(r);
        };
        for offset in (1..=history).rev() {
            screen.set_scrollback(offset);
            push(screen, 0);
        }
        screen.set_scrollback(0);
        (0..ROWS).for_each(|r| push(screen, r));
        while lines.last().is_some_and(Vec::is_empty) {
            lines.pop();
        }
        lines
    }

    pub fn text(&self) -> String {
        self.lines()
            .iter()
            .map(|line| line.iter().map(|s| s.text.as_str()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        if self.exit_code().is_none() {
            self.kill();
        }
    }
}

/// `whole` keeps trailing spaces: in a wrapped row they are part of the text.
fn row(screen: &vt100::Screen, r: u16, whole: bool) -> Line {
    let mut line: Line = Vec::new();
    for c in 0..COLS {
        let Some(cell) = screen.cell(r, c) else { break };
        if cell.is_wide_continuation() {
            continue;
        }
        let color = match cell.fgcolor() {
            vt100::Color::Default => None,
            vt100::Color::Rgb(r, g, b) => Some((r, g, b)),
            vt100::Color::Idx(i) => Some(indexed(i)),
        };
        let text = if cell.has_contents() { cell.contents() } else { " " };
        match line.last_mut() {
            Some(span) if span.color == color && span.bold == cell.bold() => {
                span.text.push_str(text);
            }
            _ => line.push(Span { text: text.into(), color, bold: cell.bold() }),
        }
    }
    while let Some(last) = line.last_mut().filter(|_| !whole) {
        last.text.truncate(last.text.trim_end().len());
        if !last.text.is_empty() {
            break;
        }
        line.pop();
    }
    line
}

/// The 256 terminal colors as red, green and blue.
fn indexed(i: u8) -> (u8, u8, u8) {
    const BASE: [(u8, u8, u8); 16] = [
        (0, 0, 0),
        (205, 49, 49),
        (13, 188, 121),
        (229, 229, 16),
        (36, 114, 200),
        (188, 63, 188),
        (17, 168, 205),
        (229, 229, 229),
        (102, 102, 102),
        (241, 76, 76),
        (35, 209, 139),
        (245, 245, 67),
        (59, 142, 234),
        (214, 112, 214),
        (41, 184, 219),
        (255, 255, 255),
    ];
    match i {
        0..16 => BASE[usize::from(i)],
        16..232 => {
            let n = i - 16;
            let level = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
            (level(n / 36), level(n / 6 % 6), level(n % 6))
        }
        232.. => {
            let v = 8 + (i - 232) * 10;
            (v, v, v)
        }
    }
}
