//! The commands and flags, read from the CLI's own `--help --json`.

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// Flags every command takes.
const SHARED: [&str; 4] = ["cwd", "details", "json", "compact"];

#[derive(Debug, Clone, Serialize)]
pub struct Flag {
    pub name: String,
    /// Placeholder such as `N` or `FILE`. A flag without one is a checkbox.
    pub value: Option<String>,
    pub help: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Command {
    pub name: String,
    pub title: String,
    pub usage: String,
    pub impact: String,
    pub examples: Vec<String>,
    pub flags: Vec<Flag>,
}

impl Command {
    pub fn flag(&self, name: &str) -> Option<&Flag> {
        self.flags.iter().find(|f| f.name == name)
    }

    /// True when the command runs project code or changes project files.
    pub fn needs_confirmation(&self) -> bool {
        matches!(self.impact.as_str(), "run" | "apply" | "undo")
    }

    /// Whether the command takes a workload after `--`.
    pub fn takes_workload(&self) -> bool {
        self.usage.contains("COMMAND")
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Catalog {
    pub version: String,
    pub commands: Vec<Command>,
}

#[derive(Deserialize)]
struct Help {
    version: String,
    topics: serde_json::Map<String, serde_json::Value>,
    flags: BTreeMap<String, String>,
}

#[derive(Deserialize)]
struct Topic {
    title: String,
    usage: String,
    impact: String,
    #[serde(default)]
    examples: Vec<String>,
    #[serde(default)]
    options: Vec<String>,
}

/// One filled-in form.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Request {
    pub command: String,
    /// Project folder.
    pub cwd: String,
    /// Flags that take a value. Repeatable ones hold one entry per line.
    pub values: BTreeMap<String, String>,
    pub switches: BTreeSet<String>,
    /// Program and arguments that go after `--`.
    pub workload: String,
    /// The example name for `demo`.
    pub positional: String,
}

impl Request {
    pub fn new(command: &str) -> Self {
        Self { command: command.into(), ..Self::default() }
    }

    pub fn set(&mut self, flag: &str, value: &str) {
        self.values.insert(flag.into(), value.into());
    }

    pub fn switch(&mut self, flag: &str) {
        self.switches.insert(flag.into());
    }
}

/// Split a typed command line into arguments. Quotes group words. A backslash
/// stays literal, so Windows paths work.
pub fn split_words(line: &str) -> Result<Vec<String>> {
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut quote = None;
    for c in line.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => word.get_or_insert_default().push(c),
            None if c == '"' || c == '\'' => {
                quote = Some(c);
                word.get_or_insert_default();
            }
            None if c.is_whitespace() => words.extend(word.take()),
            None => word.get_or_insert_default().push(c),
        }
    }
    if quote.is_some() {
        bail!("A quote is not closed: {line}");
    }
    words.extend(word);
    Ok(words)
}

impl Catalog {
    pub fn load(cli: &Path) -> Result<Self> {
        let out = std::process::Command::new("node")
            .arg(cli)
            .args(["--help", "--json"])
            .output()
            .context("Start node. Node.js 24.14 or newer must be on PATH.")?;
        if !out.status.success() {
            bail!("{}", String::from_utf8_lossy(&out.stderr));
        }
        Self::parse(&String::from_utf8(out.stdout)?)
    }

    fn parse(json: &str) -> Result<Self> {
        let help: Help = serde_json::from_str(json)?;
        let flags: Vec<Flag> = help
            .flags
            .iter()
            .map(|(key, text)| {
                let (name, value) = match key.split_once(' ') {
                    Some((name, value)) => (name, Some(value.to_string())),
                    None => (key.as_str(), None),
                };
                Flag { name: name.into(), value, help: text.clone() }
            })
            .collect();
        let mut commands = Vec::new();
        for (name, raw) in help.topics {
            let topic: Topic = serde_json::from_value(raw)?;
            let wanted = |f: &&Flag| topic.options.contains(&f.name) || SHARED.contains(&f.name.as_str());
            // `demo` rejects --cwd and `mcp` rejects the output flags, although
            // the help data lists them as shared.
            let allowed = |f: &&Flag| match name.as_str() {
                "demo" => f.name != "cwd",
                "mcp" => !["details", "json", "compact"].contains(&f.name.as_str()),
                _ => true,
            };
            commands.push(Command {
                flags: flags.iter().filter(wanted).filter(allowed).cloned().collect(),
                name,
                title: topic.title,
                usage: topic.usage,
                impact: topic.impact,
                examples: topic.examples,
            });
        }
        Ok(Self { version: help.version, commands })
    }

    pub fn command(&self, name: &str) -> Option<&Command> {
        self.commands.iter().find(|c| c.name == name)
    }

    /// The command in a typed argument list, and the options that pick its project and patch.
    /// Options may come first.
    pub fn typed<'a>(&self, args: &'a [String]) -> (Option<&'a str>, Vec<String>) {
        let takes_value = |word: &str| {
            let flag = word.strip_prefix("--");
            flag.is_some_and(|n| self.commands.iter().filter_map(|c| c.flag(n)).any(|f| f.value.is_some()))
        };
        let (mut name, mut patch) = (None, Vec::new());
        let mut words = args.iter().take_while(|a| *a != "--");
        while let Some(word) = words.next() {
            let value = if takes_value(word) { words.next() } else { None };
            if !word.starts_with('-') {
                name = name.or(Some(word.as_str()));
            } else if ["--cwd", "--session", "--attempt"].contains(&word.split('=').next().unwrap_or_default()) {
                patch.push(word.clone());
                patch.extend(value.cloned());
            }
        }
        (name, patch)
    }

    /// The argument list for the CLI. Never goes through a shell.
    pub fn args(&self, request: &Request) -> Result<Vec<String>> {
        let command = self.command(&request.command).with_context(|| format!("Unknown command {}", request.command))?;
        let used = |name: &str| {
            request.switches.contains(name) || request.values.get(name).is_some_and(|v| !v.trim().is_empty())
        };
        if ["auto", "native", "port"].iter().filter(|m| used(m)).count() > 1 {
            bail!("Pick only one of auto, native and port.");
        }
        if used("base") && used("since") {
            bail!("Pick base or since, not both.");
        }
        let mut args = vec![command.name.clone()];
        if command.name == "demo" && !request.positional.trim().is_empty() {
            args.push(request.positional.trim().into());
        }
        for (name, value) in &request.values {
            if value.trim().is_empty() || name == "cwd" {
                continue;
            }
            if command.flag(name).is_none_or(|f| f.value.is_none()) {
                bail!("{} does not take --{name}.", command.name);
            }
            let lines: Vec<&str> = if name == "also" { value.lines().collect() } else { vec![value] };
            for line in lines.into_iter().map(str::trim).filter(|l| !l.is_empty()) {
                args.extend([format!("--{name}"), line.into()]);
            }
        }
        for name in &request.switches {
            if command.flag(name).is_none_or(|f| f.value.is_some()) {
                bail!("{} does not take --{name}.", command.name);
            }
            args.push(format!("--{name}"));
        }
        if command.flag("cwd").is_some() && !request.cwd.trim().is_empty() {
            args.extend(["--cwd".into(), request.cwd.trim().into()]);
        }
        let workload = split_words(&request.workload)?;
        if !workload.is_empty() {
            args.push("--".into());
            args.extend(workload);
        }
        Ok(args)
    }
}
