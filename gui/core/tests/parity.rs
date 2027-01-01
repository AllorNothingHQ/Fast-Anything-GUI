//! Every command and flag the terminal CLI accepts must be reachable from the GUI model.
use fa_gui_core::{Catalog, Request, cli_path};
use std::path::{Path, PathBuf};

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn catalog() -> Catalog {
    Catalog::load(&cli_path().expect("run `npm run build` first")).expect("help --json")
}

/// The quoted names in `const <name> = [ ... ];` inside cli.ts.
fn parser_list(source: &str, name: &str) -> Vec<String> {
    let start = source.find(&format!("const {name} = [")).expect("list in cli.ts");
    let body = &source[start..start + source[start..].find("];").expect("end of list")];
    body.split('\'').skip(1).step_by(2).map(String::from).collect()
}

#[test]
fn every_parser_flag_is_reachable() {
    let source = std::fs::read_to_string(repo().join("src/cli.ts")).expect("cli.ts");
    let catalog = catalog();
    let mut wanted = parser_list(&source, "strings");
    wanted.extend(parser_list(&source, "booleans"));
    let limits = std::fs::read_to_string(repo().join("src/limits.ts")).expect("limits.ts");
    assert!(limits.contains("limitFlags"));
    // Parser-only names: `mode` is what --auto, --native and --port set, and
    // help and version are the app's own help panel and title.
    let replaced = ["mode", "help", "version"];
    let missing: Vec<_> = wanted
        .iter()
        .filter(|f| !replaced.contains(&f.as_str()))
        .filter(|f| !catalog.commands.iter().any(|c| c.flag(f).is_some()))
        .collect();
    assert!(wanted.len() > 60, "cli.ts lists not read: {}", wanted.len());
    assert!(missing.is_empty(), "no form field for: {missing:?}");
}

#[test]
fn every_command_has_a_form() {
    let catalog = catalog();
    let names: Vec<_> = catalog.commands.iter().map(|c| c.name.as_str()).collect();
    for name in [
        "inspect",
        "init",
        "scan",
        "context",
        "plan",
        "optimize",
        "go",
        "prepare",
        "verify",
        "check",
        "size",
        "resources",
        "leaks",
        "service",
        "guard",
        "investigate",
        "pr",
        "studio",
        "status",
        "history",
        "report",
        "diff",
        "apply",
        "undo",
        "doctor",
        "languages",
        "demo",
        "mcp",
    ] {
        assert!(names.contains(&name), "missing {name}");
    }
}

#[test]
fn builds_the_argument_list() {
    let catalog = catalog();
    let mut request = Request::new("scan");
    request.cwd = "C:\\my app".into();
    request.set("focus", "src/a.ts::f");
    request.switch("quick");
    request.workload = r#"node "my bench.mjs" --n 3"#.into();
    assert_eq!(
        catalog.args(&request).expect("valid"),
        ["scan", "--focus", "src/a.ts::f", "--quick", "--cwd", "C:\\my app", "--", "node", "my bench.mjs", "--n", "3"]
    );
}

#[test]
fn follows_the_parser_rules() {
    let catalog = catalog();
    let mut demo = Request::new("demo");
    demo.cwd = "x".into();
    demo.positional = "leaks".into();
    assert_eq!(catalog.args(&demo).expect("valid"), ["demo", "leaks"]);

    let mut modes = Request::new("plan");
    modes.switch("native");
    modes.switch("port");
    assert!(catalog.args(&modes).is_err());

    let mut also = Request::new("go");
    also.set("also", "a.ts::x\nb.ts::y");
    assert_eq!(catalog.args(&also).expect("valid"), ["go", "--also", "a.ts::x", "--also", "b.ts::y"]);

    assert!(catalog.args(&Request::new("nope")).is_err());
}

#[test]
fn asks_before_running_or_changing_code() {
    let catalog = catalog();
    for name in ["scan", "optimize", "apply", "undo", "demo", "pr"] {
        assert!(catalog.command(name).expect(name).needs_confirmation(), "{name}");
    }
    for name in ["status", "diff", "history", "inspect"] {
        assert!(!catalog.command(name).expect(name).needs_confirmation(), "{name}");
    }
}

/// The web page sends the diff before a typed `apply` with each word quoted this way.
#[test]
fn splits_words_the_page_quoted() {
    let words = fa_gui_core::split_words(r#"diff "--cwd" "C:\my app" "a"'"'"b'c" """#).expect("split");
    assert_eq!(words, ["diff", "--cwd", r"C:\my app", "a\"b'c", ""]);
}

/// The diff before a typed `apply` must be of the patch that gets applied.
#[test]
fn finds_the_typed_command_and_its_patch() {
    let catalog = catalog();
    for (line, name, patch) in [
        ("apply", "apply", ""),
        ("apply --attempt a1 --json --session s1", "apply", "--attempt a1 --session s1"),
        ("--cwd ../other apply --session=s1", "apply", "--cwd ../other --session=s1"),
        ("--session apply undo", "undo", "--session apply"),
        ("scan --quick -- apply --attempt a1", "scan", ""),
    ] {
        let args = fa_gui_core::split_words(line).expect("split");
        let (found, options) = catalog.typed(&args);
        assert_eq!((found, options.join(" ").as_str()), (Some(name), patch), "{line}");
    }
    assert_eq!(catalog.typed(&[]), (None, Vec::new()));
}
