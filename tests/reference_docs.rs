//! Check that the reference documentation (`docs/src/reference/`) covers
//! the CLI: every command has a `### \`<command>\`` section, whose table
//! lists exactly the command's arguments and options, as `--help` shows
//! them (e.g. `-i, --image <IMAGE>`, `<SLUG>`, `[PORT]`).

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use clap::{Arg, Command, CommandFactory};
use mbox::cli::Cli;

/// Documented commands: `"vm create"` -> the first cells of its table rows.
fn documented() -> BTreeMap<String, BTreeSet<String>> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/src/reference");
    let mut commands = BTreeMap::new();
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|e| e != "md") {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap();
        let mut current: Option<String> = None;
        for line in text.lines() {
            if let Some(heading) = line.strip_prefix("### `") {
                let name = heading.split('`').next().unwrap().to_string();
                assert!(
                    commands.insert(name.clone(), BTreeSet::new()).is_none(),
                    "'{name}' is documented twice"
                );
                current = Some(name);
            } else if line.starts_with("#") || line.starts_with("</div>") {
                current = None;
            } else if let Some(name) = &current
                && let Some(cell) = line.strip_prefix("| `")
            {
                let cell = cell.split('`').next().unwrap().to_string();
                commands.get_mut(name).unwrap().insert(cell);
            }
        }
    }
    commands
}

fn value_name(arg: &Arg) -> String {
    arg.get_value_names()
        .and_then(|names| names.first())
        .map_or_else(|| arg.get_id().as_str().to_uppercase(), |n| n.to_string())
}

/// How `--help` shows `arg`.
fn display(arg: &Arg) -> String {
    if arg.is_positional() {
        let name = value_name(arg);
        return if arg.is_required_set() {
            format!("<{name}>")
        } else {
            format!("[{name}]")
        };
    }
    let mut out = String::new();
    if let Some(short) = arg.get_short() {
        out.push_str(&format!("-{short}, "));
    }
    out.push_str(&format!("--{}", arg.get_long().unwrap()));
    if arg.get_action().takes_values() {
        out.push_str(&format!(" <{}>", value_name(arg)));
    }
    out
}

/// Leaf commands under `cmd`, as `"vm create"`, with their arguments.
fn leaves(cmd: &Command, prefix: &str, out: &mut BTreeMap<String, BTreeSet<String>>) {
    for sub in cmd.get_subcommands() {
        if sub.get_name() == "help" || sub.is_hide_set() {
            continue;
        }
        let name = format!("{prefix}{}", sub.get_name());
        if sub.has_subcommands() {
            leaves(sub, &format!("{name} "), out);
        } else {
            let args = sub
                .get_arguments()
                .filter(|a| !a.is_hide_set() && a.get_id() != "help" && a.get_id() != "version")
                .map(display)
                .collect();
            out.insert(name, args);
        }
    }
}

#[test]
fn reference_covers_cli() {
    let mut expected = BTreeMap::new();
    leaves(&Cli::command(), "", &mut expected);
    let documented = documented();
    let mut problems = vec![];
    for (name, args) in &expected {
        let Some(doc_args) = documented.get(name) else {
            problems.push(format!("'mbox {name}' isn't documented"));
            continue;
        };
        for missing in args.difference(doc_args) {
            problems.push(format!("'mbox {name}': '{missing}' isn't documented"));
        }
        for extra in doc_args.difference(args) {
            problems.push(format!(
                "'mbox {name}': '{extra}' is documented, but doesn't exist"
            ));
        }
    }
    for name in documented.keys() {
        if !expected.contains_key(name) {
            problems.push(format!("'mbox {name}' is documented, but doesn't exist"));
        }
    }
    assert!(
        problems.is_empty(),
        "docs/src/reference/ doesn't match the CLI:\n{}",
        problems.join("\n")
    );
}

#[test]
fn reference_covers_features() {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/src/reference/repository-features.md");
    let text = std::fs::read_to_string(path).unwrap();
    for feature in mbox::feature::FEATURES {
        assert!(
            text.contains(&format!("| `{}`", feature.name)),
            "Feature '{}' isn't in the table in repository-features.md",
            feature.name
        );
    }
}
