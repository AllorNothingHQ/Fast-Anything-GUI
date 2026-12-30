//! The native desktop window, on the same core as the web GUI.
//! It runs on your own machine as your own user, so it has no sign-in.

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use eframe::egui::{self, Color32, FontId, RichText, TextFormat, text::LayoutJob};
use fa_gui_core::{Catalog, Job, Line, Request, cli_path, split_words};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

const CORAL: Color32 = Color32::from_rgb(255, 106, 43);
const IVORY: Color32 = Color32::from_rgb(243, 240, 231);
const MUTED: Color32 = Color32::from_rgb(161, 165, 169);
const MINT: Color32 = Color32::from_rgb(83, 217, 174);
const AMBER: Color32 = Color32::from_rgb(255, 196, 101);
const RAW: &str = "Type any command";
const EXAMPLES: [&str; 7] = ["", "memory", "speed", "cpu", "leaks", "resources", "matrix"];
const GROUPS: [(&str, &[&str]); 5] = [
    ("MEASURE", &["inspect", "init", "scan", "context", "plan"]),
    ("OPTIMIZE", &["optimize", "go", "prepare", "verify"]),
    ("MONITOR", &["check", "size", "resources", "leaks", "service", "guard", "investigate"]),
    ("REVIEW", &["pr", "studio", "status", "history", "report", "diff", "apply", "undo"]),
    ("SETUP", &["doctor", "languages", "demo", "mcp"]),
];

/// A command waiting for the user's yes.
struct Pending {
    args: Vec<String>,
    cwd: PathBuf,
    note: &'static str,
    /// For apply: the diff of the patch, while and after it loads.
    diff: Option<Job>,
}

struct Running {
    job: Job,
    label: String,
    lines: Vec<Line>,
    seen: u64,
    done: bool,
}

struct Gui {
    cli: PathBuf,
    catalog: Catalog,
    current: String,
    drafts: BTreeMap<String, Request>,
    raw: String,
    cwd: String,
    search: String,
    error: String,
    pending: Option<Pending>,
    running: Option<Running>,
    send_keys: bool,
}

fn quoted(args: &[String]) -> String {
    let words: Vec<String> =
        args.iter().map(|a| if a.contains([' ', '"']) { format!("\"{a}\"") } else { a.clone() }).collect();
    format!("fast-anything {}", words.join(" "))
}

fn exit_name(code: u32) -> String {
    match code {
        0 => "Done".into(),
        1 => "Error".into(),
        3 => "No verified change, or a limit was not met".into(),
        130 => "Cancelled".into(),
        other => format!("Exit {other}"),
    }
}

/// Report files named in the output. Long paths wrap, so lines are joined.
fn reports(lines: &[Line]) -> Vec<PathBuf> {
    let text: String = lines
        .iter()
        .map(|l| l.iter().map(|s| s.text.as_str()).collect::<String>().trim().to_string())
        .collect::<Vec<_>>()
        .join("\n")
        .replace('\n', "");
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"));
    let mut found = Vec::new();
    for name in ["report.html", "studio.html", "PROOF.md"] {
        for (end, _) in text.match_indices(name) {
            let before = &text[..end + name.len()];
            // The path starts at the last `~`, drive letter or double space.
            let start = before
                .rfind("~\\")
                .or_else(|| before.rfind("~/"))
                .or_else(|| before.rfind(":\\").and_then(|i| i.checked_sub(1)))
                .or_else(|| before.rfind("  /").map(|i| i + 2));
            let Some(start) = start else { continue };
            let path = &before[start..];
            let path = match (path.strip_prefix('~'), &home) {
                (Some(rest), Some(home)) => PathBuf::from(home).join(rest.trim_start_matches(['/', '\\'])),
                _ => PathBuf::from(path),
            };
            if path.is_file() && !found.contains(&path) {
                found.push(path);
            }
        }
    }
    found
}

fn layout(line: &Line) -> LayoutJob {
    let mut job = LayoutJob::default();
    for span in line {
        let color = span.color.map_or(IVORY, |(r, g, b)| Color32::from_rgb(r, g, b));
        job.append(&span.text, 0.0, TextFormat { font_id: FontId::monospace(12.5), color, ..Default::default() });
    }
    if line.is_empty() {
        job.append(" ", 0.0, TextFormat { font_id: FontId::monospace(12.5), ..Default::default() });
    }
    job
}

fn terminal(ui: &mut egui::Ui, id: &str, lines: &[Line]) {
    let height = ui.fonts_mut(|f| f.row_height(&FontId::monospace(12.5)));
    egui::ScrollArea::both().id_salt(id).auto_shrink(false).stick_to_bottom(true).show_rows(
        ui,
        height,
        lines.len(),
        |ui, rows| {
            for line in &lines[rows] {
                ui.add(egui::Label::new(layout(line)).extend());
            }
        },
    );
}

/// Keys as a terminal sends them.
fn key_code(key: egui::Key, ctrl: bool) -> Option<String> {
    use egui::Key;
    if ctrl {
        let name = key.name();
        return (name.len() == 1 && name.as_bytes()[0].is_ascii_uppercase())
            .then(|| char::from(name.as_bytes()[0] - b'@').to_string());
    }
    let code = match key {
        Key::Enter => "\r",
        Key::Escape => "\x1b",
        Key::Backspace => "\x7f",
        Key::Tab => "\t",
        Key::ArrowUp => "\x1b[A",
        Key::ArrowDown => "\x1b[B",
        Key::ArrowRight => "\x1b[C",
        Key::ArrowLeft => "\x1b[D",
        Key::Home => "\x1b[H",
        Key::End => "\x1b[F",
        Key::PageUp => "\x1b[5~",
        Key::PageDown => "\x1b[6~",
        _ => return None,
    };
    Some(code.into())
}

impl Gui {
    fn form(&self) -> Request {
        let mut form = self.drafts.get(&self.current).cloned().unwrap_or_default();
        form.command.clone_from(&self.current);
        form.cwd.clone_from(&self.cwd);
        form
    }

    fn args(&self) -> anyhow::Result<Vec<String>> {
        if self.current == RAW { split_words(&self.raw) } else { self.catalog.args(&self.form()) }
    }

    fn folder(&self) -> anyhow::Result<PathBuf> {
        let path = PathBuf::from(self.cwd.trim());
        anyhow::ensure!(path.is_dir(), "Project folder not found: {}", path.display());
        Ok(path)
    }

    fn busy(&self) -> bool {
        self.running.as_ref().is_some_and(|r| r.job.exit_code().is_none())
    }

    fn start(&mut self, args: &[String], cwd: &std::path::Path, label: String) {
        if self.busy() {
            self.error = "A command is running. Stop it first.".into();
            return;
        }
        match Job::cli(&self.cli, args, Some(cwd)) {
            Ok(job) => {
                self.running = Some(Running { job, label, lines: Vec::new(), seen: 0, done: false });
                self.error.clear();
            }
            Err(error) => self.error = error.to_string(),
        }
    }

    /// The Run button: ask first when the command runs or changes code.
    fn submit(&mut self) {
        let prepared = self.args().and_then(|args| Ok((args, self.folder()?)));
        let (args, cwd) = match prepared {
            Ok(value) => value,
            Err(error) => return self.error = error.to_string(),
        };
        let raw = self.current == RAW;
        let confirm = raw || self.catalog.command(&self.current).is_some_and(|c| c.needs_confirmation());
        if !confirm {
            let label = quoted(&args);
            return self.start(&args, &cwd, label);
        }
        let name = args.first().cloned().unwrap_or_default();
        let note = match name.as_str() {
            "apply" => "This changes files in your project. Review the diff below.",
            "undo" => "This restores files changed by an earlier apply.",
            _ => "Project code runs with your permissions. Use trusted projects.",
        };
        let diff = (name == "apply").then(|| {
            let mut request = Request::new("diff");
            request.cwd.clone_from(&self.cwd);
            let form = self.form();
            for key in ["session", "attempt"] {
                if let Some(value) = form.values.get(key) {
                    request.set(key, value);
                }
            }
            self.catalog.args(&request).and_then(|a| Job::cli(&self.cli, &a, Some(&cwd)))
        });
        let diff = match diff.transpose() {
            Ok(diff) => diff,
            Err(error) => return self.error = format!("Cannot show the diff: {error}"),
        };
        self.pending = Some(Pending { args, cwd, note, diff });
    }

    fn menu(&mut self) {
        match self.folder() {
            Ok(cwd) => {
                let args = vec!["--cwd".into(), cwd.display().to_string()];
                self.start(&args, &cwd, "keyboard menu".into());
                self.send_keys = true;
            }
            Err(error) => self.error = error.to_string(),
        }
    }

    fn sidebar(&mut self, ui: &mut egui::Ui) {
        ui.add(egui::TextEdit::singleline(&mut self.search).hint_text("Search commands and options"));
        let words: Vec<String> = self.search.to_lowercase().split_whitespace().map(String::from).collect();
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            let listed: Vec<&str> = GROUPS.iter().flat_map(|(_, n)| n.iter().copied()).collect();
            let other: Vec<&str> =
                self.catalog.commands.iter().map(|c| c.name.as_str()).filter(|n| !listed.contains(n)).collect();
            let mut pick = None;
            for (title, names) in GROUPS.iter().copied().chain([("OTHER", other.as_slice())]) {
                let found: Vec<&str> = names
                    .iter()
                    .copied()
                    .filter(|name| {
                        self.catalog.command(name).is_some_and(|c| {
                            let mut text = format!("{name} {}", c.title);
                            for f in &c.flags {
                                text.push_str(&format!(" {} {}", f.name, f.help));
                            }
                            let text = text.to_lowercase();
                            words.iter().all(|w| text.contains(w))
                        })
                    })
                    .collect();
                if found.is_empty() {
                    continue;
                }
                ui.add_space(6.0);
                ui.label(RichText::new(title).small().color(MUTED));
                for name in found {
                    if ui.selectable_label(self.current == name, name).clicked() {
                        pick = Some(name.to_string());
                    }
                }
            }
            ui.add_space(6.0);
            ui.label(RichText::new("TERMINAL").small().color(MUTED));
            if ui.selectable_label(self.current == RAW, RAW).clicked() {
                pick = Some(RAW.to_string());
            }
            if ui.add_enabled(!self.busy(), egui::Button::new("Keyboard menu")).clicked() {
                self.menu();
            }
            if let Some(name) = pick {
                self.current = name;
                self.error.clear();
            }
        });
    }

    fn fields(&mut self, ui: &mut egui::Ui) {
        if self.current == RAW {
            ui.heading(RAW);
            ui.label("The same words you type after fast-anything in a terminal.");
            ui.add(
                egui::TextEdit::singleline(&mut self.raw)
                    .hint_text("scan --quick -- node bench.mjs")
                    .desired_width(f32::INFINITY),
            );
            return;
        }
        let Some(command) = self.catalog.command(&self.current) else { return };
        let draft = self.drafts.entry(self.current.clone()).or_default();
        ui.heading(&command.name);
        ui.label(RichText::new(&command.title).color(MUTED));
        ui.label(RichText::new(format!("fast-anything {}", command.usage)).monospace());
        ui.add_space(8.0);
        if command.name == "demo" {
            ui.label("Example");
            egui::ComboBox::from_id_salt("example")
                .selected_text(if draft.positional.is_empty() { "(default)" } else { &draft.positional })
                .show_ui(ui, |ui| {
                    for name in EXAMPLES {
                        let label = if name.is_empty() { "(default)" } else { name };
                        ui.selectable_value(&mut draft.positional, name.to_string(), label);
                    }
                });
        }
        if command.takes_workload() {
            ui.label("Command to measure (after --)");
            ui.add(
                egui::TextEdit::singleline(&mut draft.workload)
                    .hint_text("node bench.mjs")
                    .desired_width(f32::INFINITY),
            );
        }
        for flag in command.flags.iter().filter(|f| f.name != "cwd") {
            ui.add_space(4.0);
            if let Some(placeholder) = &flag.value {
                ui.label(format!("--{} {placeholder}", flag.name));
                let value = draft.values.entry(flag.name.clone()).or_default();
                let edit = if flag.name == "also" {
                    egui::TextEdit::multiline(value).desired_rows(2)
                } else {
                    egui::TextEdit::singleline(value)
                };
                ui.add(edit.desired_width(f32::INFINITY));
            } else {
                let mut on = draft.switches.contains(&flag.name);
                if ui.checkbox(&mut on, format!("--{}", flag.name)).changed() {
                    if on {
                        draft.switches.insert(flag.name.clone());
                    } else {
                        draft.switches.remove(&flag.name);
                    }
                }
            }
            ui.label(RichText::new(&flag.help).small().color(MUTED));
        }
        if !command.examples.is_empty() {
            ui.collapsing("Examples", |ui| {
                for example in &command.examples {
                    ui.label(RichText::new(format!("fast-anything {example}")).monospace());
                }
            });
        }
    }

    fn output(&mut self, ui: &mut egui::Ui) {
        let Some(running) = &mut self.running else {
            ui.label(RichText::new("No run yet").color(MUTED));
            return;
        };
        let exit = running.job.exit_code();
        if !running.done {
            let revision = running.job.revision();
            if revision != running.seen || exit.is_some() {
                running.lines = running.job.lines();
                running.seen = revision;
                running.done = exit.is_some();
            }
            ui.ctx().request_repaint_after(Duration::from_millis(150));
        }
        ui.horizontal_wrapped(|ui| {
            let status = exit.map_or_else(|| "Running".into(), exit_name);
            ui.label(format!("{status} · {}", running.label));
        });
        ui.horizontal_wrapped(|ui| {
            let active = exit.is_none();
            if ui.add_enabled(active, egui::Button::new("Stop (Ctrl+C)")).clicked() {
                running.job.cancel();
            }
            if ui.add_enabled(active, egui::Button::new("Force stop")).clicked() {
                running.job.kill();
            }
            ui.add_enabled(active, egui::Checkbox::new(&mut self.send_keys, "Send my keys to the command"));
            if ui.button("Copy output").clicked() {
                ui.ctx().copy_text(running.job.text());
            }
            if running.done {
                for path in reports(&running.lines) {
                    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                    if ui.link(RichText::new(format!("Open {name}")).color(MINT)).clicked()
                        && let Err(error) = open::that(&path)
                    {
                        self.error = error.to_string();
                    }
                }
            }
        });
        if self.send_keys && exit.is_none() && ui.memory(|m| m.focused().is_none()) {
            let events = ui.input(|i| i.events.clone());
            for event in events {
                let keys = match event {
                    egui::Event::Text(text) => Some(text),
                    egui::Event::Key { key, pressed: true, modifiers, .. } => key_code(key, modifiers.ctrl),
                    // Ctrl+C arrives as a copy request.
                    egui::Event::Copy => Some("\x03".into()),
                    _ => None,
                };
                if let Some(keys) = keys {
                    let _ = running.job.send(&keys);
                }
            }
        }
        egui::Frame::new()
            .fill(Color32::from_rgb(9, 10, 11))
            .inner_margin(8)
            .show(ui, |ui| terminal(ui, "output", &running.lines));
    }

    fn confirm(&mut self, ctx: &egui::Context) {
        let Some(pending) = &self.pending else { return };
        let mut answer = None;
        let modal = egui::Modal::new(egui::Id::unique("confirm")).show(ctx, |ui| {
            ui.set_width(720.0);
            ui.heading("Run this command?");
            ui.label(pending.note);
            ui.label(RichText::new(quoted(&pending.args)).monospace().color(MINT));
            let mut ready = true;
            if let Some(diff) = &pending.diff {
                let exit = diff.exit_code();
                ready = exit == Some(0);
                if exit.is_none() {
                    ui.label("Loading the diff…");
                    ui.ctx().request_repaint_after(Duration::from_millis(150));
                }
                ui.allocate_ui(egui::vec2(720.0, 320.0), |ui| {
                    terminal(ui, "diff", &diff.lines());
                });
            }
            ui.horizontal(|ui| {
                if ui.button("Cancel").clicked() {
                    answer = Some(false);
                }
                let run = egui::Button::new(RichText::new("Run").color(Color32::BLACK)).fill(CORAL);
                if ui.add_enabled(ready, run).clicked() {
                    answer = Some(true);
                }
            });
        });
        if modal.should_close() {
            answer = Some(false);
        }
        match answer {
            Some(true) => {
                if let Some(p) = self.pending.take() {
                    let label = quoted(&p.args);
                    self.start(&p.args, &p.cwd, label);
                }
            }
            Some(false) => self.pending = None,
            None => {}
        }
    }
}

impl eframe::App for Gui {
    /// Closing the window stops a running command the clean way.
    fn on_exit(&mut self) {
        let Some(running) = &self.running else { return };
        running.job.cancel();
        for _ in 0..80 {
            if running.job.exit_code().is_some() {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::Panel::top("head").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("FAST").strong().size(18.0));
                ui.label(RichText::new("ANYTHING").strong().size(18.0).color(CORAL));
                ui.label(RichText::new(format!("v{}", self.catalog.version)).color(MUTED));
                ui.separator();
                ui.label("Project folder");
                ui.add(egui::TextEdit::singleline(&mut self.cwd).desired_width(ui.available_width() - 80.0));
                if ui.button("Browse").clicked()
                    && let Some(folder) = rfd::FileDialog::new().set_directory(&self.cwd).pick_folder()
                {
                    self.cwd = folder.display().to_string();
                }
            });
        });
        egui::Panel::left("commands").default_size(190.0).show(ui, |ui| self.sidebar(ui));
        egui::Panel::left("form").default_size(360.0).resizable(true).show(ui, |ui| {
            egui::Panel::bottom("run").show(ui, |ui| {
                match self.args() {
                    Ok(args) => ui.label(RichText::new(quoted(&args)).monospace().color(MINT)),
                    Err(error) => ui.label(RichText::new(error.to_string()).color(AMBER)),
                };
                if !self.error.is_empty() {
                    ui.label(RichText::new(&self.error).color(AMBER));
                }
                let run = egui::Button::new(RichText::new("Run").color(Color32::BLACK)).fill(CORAL);
                if ui.add_enabled(!self.busy(), run).clicked() {
                    self.submit();
                }
                ui.add_space(4.0);
            });
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| self.fields(ui));
        });
        egui::CentralPanel::default().show(ui, |ui| self.output(ui));
        self.confirm(ui.ctx());
    }
}

/// The window build has no console, so a startup problem needs its own box.
fn main() {
    if let Err(error) = window() {
        rfd::MessageDialog::new()
            .set_title("Fast Anything")
            .set_description(format!("{error:#}"))
            .set_level(rfd::MessageLevel::Error)
            .show();
        std::process::exit(1);
    }
}

fn window() -> anyhow::Result<()> {
    let cli = cli_path()
        .ok_or_else(|| anyhow::anyhow!("dist/cli.js not found. Run `npm run build` or set FAST_ANYTHING_CLI."))?;
    let gui = Gui {
        catalog: Catalog::load(&cli)?,
        cli,
        current: "inspect".into(),
        drafts: BTreeMap::new(),
        raw: String::new(),
        cwd: std::env::args()
            .nth(1)
            .or_else(|| std::env::current_dir().ok().map(|d| d.display().to_string()))
            .unwrap_or_default(),
        search: String::new(),
        error: String::new(),
        pending: None,
        running: None,
        send_keys: false,
    };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([1280.0, 800.0]).with_title("Fast Anything"),
        ..Default::default()
    };
    eframe::run_native(
        "Fast Anything",
        options,
        Box::new(|cc| {
            let mut visuals = egui::Visuals::dark();
            visuals.panel_fill = Color32::from_rgb(14, 16, 18);
            visuals.override_text_color = Some(IVORY);
            visuals.selection.bg_fill = Color32::from_rgb(90, 45, 25);
            cc.egui_ctx.set_visuals(visuals);
            Ok(Box::new(gui))
        }),
    )
    .map_err(|error| anyhow::anyhow!("{error}"))
}
