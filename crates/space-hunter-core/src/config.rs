//! `space-hunter.toml`: Custom Rules and user Protected Paths.
//!
//! Parsing is pure and never fails: a bad rule or path becomes a
//! [`ConfigProblem`] and the rest of the file still loads. Finding and
//! reading the file is Windows-only.
//!
//! ```toml
//! [protect]
//! paths = ['D:\Photos', '{user}\Projects\keep-me']
//!
//! [[rule]]
//! name = "Render output"
//! risk = "review"                 # safe | review | expert
//! paths = ['{volume}\**\render']
//! kind = "dir"
//! requires_sibling = "*.blend"
//! requires_child = ["frames"]
//! without_child = ["keep.txt"]
//! nothing_but = ["frames", "log.txt"]
//! min_age_days = 14
//! ```
//!
//! Other tables (such as `[settings]`) are left to their owners and ignored
//! here.

use std::collections::HashSet;

use serde::Deserialize;
use toml::Spanned;
use toml::de::{DeTable, DeValue, ValueDeserializer};

use crate::cleanup::path::normalize;
use crate::cleanup::{CustomRule, Environment, Pattern, RiskLevel, Rule};

/// The config file's name, in the folder `config_dir` picks.
pub const CONFIG_FILE: &str = "space-hunter.toml";
/// What Tunables were before Space Hunter changed them; see [`revert_path`].
pub const REVERT_FILE: &str = "space-hunter-revert.toml";
/// The cleanup log's name, next to the config file.
pub const LOG_FILE: &str = "space-hunter.log";

/// What a new config file holds. Everything is commented out, so it changes
/// nothing. Lines that are settings have no space after the `#`.
pub const CONFIG_TEMPLATE: &str = r##"# Settings of Space Hunter.
# To use a setting, remove the # in front of it, save this file, and choose
# "Load again" in the app. Space Hunter never changes this file by itself.
#
# Write paths in 'single quotes', so that every \ counts as it is.

#[ui]
# "system" (as Windows is set), "light" or "dark"
#theme = "system"

# After each scan, Space Hunter saves which folders and large files there were,
# so that it can show later what grew. They stay on this PC. false saves
# nothing more; what is saved already is deleted on the page "Settings".
#[snapshots]
#save = false

# Files and folders that Space Hunter must never clean, with all that is in
# them. These have to be plain paths, without * or ?.
#[protect]
#paths = ['D:\Photos', '{user}\Projects\keep-me']

# A Custom Rule: something else to clean, listed in the "Clean up" tab. It
# deletes nothing by itself. Add as many as you like, each with its own name
# and its own [[rule]] line.
#[[rule]]
#name = "Old render output"
# How careful to be:
#   "safe"    can be made again, so it is deleted for good
#   "review"  goes to the Recycle Bin, if it fits
#   "expert"  the same, for what is risky to clean
#risk = "review"
# What to clean. * is any part of a name, ** any number of folders.
# {volume} is the scanned drive, {user} your user folder, {users} the user
# folder of everybody, {windir} the Windows folder, {programdata} the folder
# for data of programs.
#paths = ['{volume}\**\render']
# "whole" cleans the match itself, "contents" only what is in it
#scope = "whole"
# Match only a "file" or only a "dir" (a folder), or "any"
#kind = "dir"
# Only if this exists next to it. * is any part of a name, {a,b} is a or b.
#requires_sibling = "*.blend"
# For folders. Only if all of these are in it, by their exact names
#requires_child = ["frames"]
# Only if none of these is in it
#without_child = ["keep.txt"]
# Only if there is nothing else in it than these
#nothing_but = ["frames", "log.txt"]
# Only if nothing in it was changed for so many days
#min_age_days = 14
"##;

/// What `space-hunter.toml` asks for.
#[derive(Clone, Debug)]
pub struct Config {
    pub rules: Vec<CustomRule>,
    /// Normalized; added to `ProtectedPaths` as `Hard`, with `add_resolved`.
    pub protect: Vec<Vec<u16>>,
    pub theme: ThemeSetting,
    /// Whether a Snapshot is saved after each Scan (R54). Also `false` when
    /// the file can't tell: the user may have turned it off there.
    pub save_snapshots: bool,
    pub problems: Vec<ConfigProblem>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            rules: Vec::new(),
            protect: Vec::new(),
            theme: ThemeSetting::default(),
            save_snapshots: true,
            problems: Vec::new(),
        }
    }
}

/// `theme` in `[ui]`.
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub enum ThemeSetting {
    /// As Windows is set.
    #[default]
    System,
    Light,
    Dark,
}

/// Something in the file that was not loaded, and where.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ConfigProblem {
    pub message: String,
    /// 1-based, when known.
    pub line: Option<usize>,
}

/// A `[[rule]]` table: its own keys, and the rest for [`Rule::from_table`].
#[derive(Deserialize)]
struct RuleDef {
    name: String,
    risk: RiskLevel,
    #[serde(flatten)]
    rule: toml::Table,
}

/// Reads `text`. Never fails: a bad rule or path is a problem, the rest load.
pub fn parse_config(text: &str, env: &Environment) -> Config {
    let mut config = Config::default();
    let line = |offset: usize| Some(line_at(text, offset));
    let top = match DeTable::parse(text) {
        Ok(top) => top.into_inner(),
        Err(e) => {
            config.problem(e.message(), e.span().and_then(|s| line(s.start)));
            config.save_snapshots = false;
            return config;
        }
    };
    for (key, value) in top {
        let at = line(value.span().start);
        match &**key.get_ref() {
            "protect" => match value.into_inner() {
                DeValue::Table(table) => parse_protect(table, text, env, &mut config),
                _ => config.problem("`protect` must be a table", at),
            },
            "ui" => match value.into_inner() {
                DeValue::Table(table) => parse_ui(table, text, &mut config),
                _ => config.problem("`ui` must be a table", at),
            },
            "snapshots" => match value.into_inner() {
                DeValue::Table(table) => parse_snapshots(table, text, &mut config),
                _ => {
                    config.problem("`snapshots` must be a table", at);
                    config.save_snapshots = false;
                }
            },
            "rule" => match value.into_inner() {
                DeValue::Array(rules) => {
                    let mut names = HashSet::new();
                    for rule in rules {
                        parse_rule(rule, text, env, &mut names, &mut config);
                    }
                }
                _ => config.problem("`rule` must be written as `[[rule]]` tables", at),
            },
            _ => {}
        }
    }
    // Keys come out sorted by name; report in file order.
    config.problems.sort_by_key(|p| p.line);
    config
}

fn parse_ui(table: DeTable<'_>, text: &str, config: &mut Config) {
    for (key, value) in table {
        let at = Some(line_at(text, key.span().start));
        if &**key.get_ref() != "theme" {
            config.problem(format!("`ui` has no `{}` key", key.get_ref()), at);
            continue;
        }
        config.theme = match value.get_ref().as_str() {
            Some("system") => ThemeSetting::System,
            Some("light") => ThemeSetting::Light,
            Some("dark") => ThemeSetting::Dark,
            _ => {
                config.problem("`ui.theme` must be \"system\", \"light\" or \"dark\"", at);
                continue;
            }
        };
    }
}

fn parse_snapshots(table: DeTable<'_>, text: &str, config: &mut Config) {
    for (key, value) in table {
        let at = Some(line_at(text, key.span().start));
        let message = match (&**key.get_ref(), value.get_ref()) {
            ("save", DeValue::Boolean(true)) => continue,
            ("save", DeValue::Boolean(false)) => {
                config.save_snapshots = false;
                continue;
            }
            ("save", _) => "`snapshots.save` must be true or false".to_string(),
            (other, _) => format!("`snapshots` has no `{other}` key"),
        };
        config.problem(message, at);
        config.save_snapshots = false;
    }
}

fn parse_protect(table: DeTable<'_>, text: &str, env: &Environment, config: &mut Config) {
    for (key, value) in table {
        let at = Some(line_at(text, key.span().start));
        if &**key.get_ref() != "paths" {
            config.problem(format!("`protect` has no `{}` key", key.get_ref()), at);
            continue;
        }
        let DeValue::Array(paths) = value.into_inner() else {
            config.problem("`protect.paths` must be a list of paths", at);
            continue;
        };
        for path in paths {
            let at = Some(line_at(text, path.span().start));
            let Some(template) = path.get_ref().as_str() else {
                config.problem("a protected path must be a string", at);
                continue;
            };
            match protect_paths(template, env) {
                Ok(paths) => {
                    for p in paths {
                        if !config.protect.contains(&p) {
                            config.protect.push(p);
                        }
                    }
                }
                Err(message) => config.problem(format!("protect `{template}`: {message}"), at),
            }
        }
    }
}

/// A `[protect]` path expanded and normalized. It must be literal.
fn protect_paths(template: &str, env: &Environment) -> Result<Vec<Vec<u16>>, String> {
    let expanded = env.expand(template).map_err(|e| e.to_string())?;
    let mut out = Vec::with_capacity(expanded.len());
    for p in expanded {
        if p.contains(['*', '?', '{', '}']) {
            return Err("a protected path cannot be a pattern".to_string());
        }
        let units: Vec<u16> = p.trim().encode_utf16().collect();
        out.push(normalize(&units).map_err(|e| e.to_string())?);
    }
    Ok(out)
}

fn parse_rule(
    value: Spanned<DeValue<'_>>,
    text: &str,
    env: &Environment,
    names: &mut HashSet<String>,
    config: &mut Config,
) {
    let at = Some(line_at(text, value.span().start));
    if !value.get_ref().is_table() {
        config.problem("`rule` must be written as `[[rule]]` tables", at);
        return;
    }
    let def = match RuleDef::deserialize(ValueDeserializer::from(value)) {
        Ok(def) => def,
        Err(e) => {
            config.problem(format!("rule: {}", e.message()), at);
            return;
        }
    };
    let name = def.name;
    let rule = match Rule::from_table(def.rule) {
        Ok(rule) => rule,
        Err(e) => {
            config.problem(format!("rule `{name}`: {}", e.message()), at);
            return;
        }
    };
    if let Err(message) = check_templates(&rule, env) {
        config.problem(format!("rule `{name}`: {message}"), at);
        return;
    }
    if !names.insert(name.clone()) {
        config.problem(format!("rule `{name}` is defined twice"), at);
        return;
    }
    config.rules.push(CustomRule {
        name,
        risk: def.risk,
        rule,
    });
}

/// Every template expands, and every expansion is a valid [`Pattern`].
fn check_templates(rule: &Rule, env: &Environment) -> Result<(), String> {
    if rule.paths.is_empty() {
        return Err("no paths".to_string());
    }
    for template in &rule.paths {
        let expanded = env
            .expand(template)
            .map_err(|e| format!("`{template}`: {e}"))?;
        for p in expanded {
            Pattern::parse(&p).map_err(|e| format!("`{template}`: {e}"))?;
        }
    }
    Ok(())
}

/// The 1-based line of a byte offset into `text`.
fn line_at(text: &str, offset: usize) -> usize {
    let end = offset.min(text.len());
    text.as_bytes()[..end]
        .iter()
        .filter(|&&b| b == b'\n')
        .count()
        + 1
}

impl Config {
    fn problem(&mut self, message: impl Into<String>, line: Option<usize>) {
        self.problems.push(ConfigProblem {
            message: message.into(),
            line,
        });
    }
}

/// The name of the file that probes whether a folder is writable.
#[cfg(windows)]
const PROBE_FILE: &str = "space-hunter.probe";

/// The first candidate folder a file can be created in. The probe file is
/// created with `CREATE_NEW` and deleted again.
#[cfg(windows)]
fn first_writable(candidates: &[std::path::PathBuf]) -> Option<std::path::PathBuf> {
    candidates.iter().find(|dir| probe(dir)).cloned()
}

#[cfg(windows)]
fn probe(dir: &std::path::Path) -> bool {
    let path = dir.join(PROBE_FILE);
    let created = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path);
    match created {
        Ok(file) => {
            drop(file);
            std::fs::remove_file(&path).is_ok()
        }
        // Left over from an earlier run: removing it proves write access.
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            path.is_file() && std::fs::remove_file(&path).is_ok()
        }
        Err(_) => false,
    }
}

/// Where `space-hunter.toml` and the log live: the .exe's folder if it is
/// writable (a portable install), else `%APPDATA%\SpaceHunter`, created.
#[cfg(windows)]
pub fn config_dir() -> std::io::Result<std::path::PathBuf> {
    let exe = std::env::current_exe()?;
    if let Some(dir) = exe
        .parent()
        .and_then(|d| first_writable(&[d.to_path_buf()]))
    {
        return Ok(dir);
    }
    appdata_dir()
}

#[cfg(windows)]
fn appdata_dir() -> std::io::Result<std::path::PathBuf> {
    let appdata = std::env::var_os("APPDATA")
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "APPDATA is not set"))?;
    let dir = std::path::PathBuf::from(appdata).join("SpaceHunter");
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// Where [`REVERT_FILE`] lives: always `%APPDATA%\SpaceHunter`, which is
/// created. Unlike [`config_dir`] this is the same with and without admin
/// rights and wherever the .exe is, so a record is found again.
#[cfg(windows)]
pub fn revert_path() -> std::io::Result<std::path::PathBuf> {
    Ok(appdata_dir()?.join(REVERT_FILE))
}

/// Where the Snapshots are: `%LOCALAPPDATA%\SpaceHunter\Snapshots`, which
/// may not exist yet. Like [`revert_path`] the same for every run, but not
/// in a folder that some companies copy between PCs (R57).
#[cfg(windows)]
pub fn snapshot_dir() -> std::io::Result<std::path::PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty());
    let local = local.ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::NotFound, "LOCALAPPDATA is not set")
    })?;
    Ok(std::path::PathBuf::from(local).join(r"SpaceHunter\Snapshots"))
}

/// Makes `dir\space-hunter.toml` from [`CONFIG_TEMPLATE`]. A file that is
/// already there is never replaced; that is `AlreadyExists`.
#[cfg(windows)]
pub fn create_config(dir: &std::path::Path) -> std::io::Result<std::path::PathBuf> {
    use std::io::Write;
    let path = dir.join(CONFIG_FILE);
    let mut file = std::fs::File::create_new(&path)?;
    // Older versions of Notepad know no other line ends.
    let text = CONFIG_TEMPLATE.replace('\n', "\r\n");
    file.write_all(text.as_bytes())?;
    Ok(path)
}

/// Reads `dir\space-hunter.toml`. A missing file is an empty [`Config`]; a
/// file that cannot be read is a problem without a line.
#[cfg(windows)]
pub fn load_config(dir: &std::path::Path, env: &Environment) -> Config {
    let path = dir.join(CONFIG_FILE);
    match std::fs::read(&path) {
        Ok(bytes) => match String::from_utf8(bytes) {
            Ok(text) => parse_config(text.strip_prefix('\u{feff}').unwrap_or(&text), env),
            Err(_) => {
                let mut c = Config::default();
                c.problem(format!("{} is not UTF-8", path.display()), None);
                c.save_snapshots = false;
                c
            }
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Config::default(),
        Err(e) => {
            let mut c = Config::default();
            c.problem(format!("cannot read {}: {e}", path.display()), None);
            c.save_snapshots = false;
            c
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cleanup::env::tests::full_env;
    use crate::cleanup::{KindFilter, RiskLevel};

    #[cfg(windows)]
    #[test]
    fn revert_path_does_not_depend_on_the_exe() {
        let p = revert_path().unwrap();
        let appdata = std::env::var_os("APPDATA").unwrap();
        assert!(p.starts_with(appdata) && p.ends_with(REVERT_FILE));
        assert!(p.parent().unwrap().is_dir());
    }

    const SAMPLE: &str = r#"
[protect]
paths = ['D:\Photos', '{user}\Projects\keep-me']

[[rule]]
name = "Unity Library folders"
risk = "review"                 # safe | review | expert
paths = ['{volume}\**\Library']
kind = "dir"
requires_sibling = "ProjectSettings"
min_age_days = 14
"#;

    fn u(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    #[test]
    fn theme_setting_is_read() {
        let env = full_env();
        assert_eq!(parse_config("", &env).theme, ThemeSetting::System);
        for (text, want) in [
            ("system", ThemeSetting::System),
            ("light", ThemeSetting::Light),
            ("dark", ThemeSetting::Dark),
        ] {
            let c = parse_config(&format!("[ui]\ntheme = '{text}'\n"), &env);
            assert_eq!(c.theme, want);
            assert!(c.problems.is_empty(), "{:?}", c.problems);
        }
    }

    #[test]
    fn config_can_turn_saving_off() {
        let saves = |text: &str| parse_config(text, &full_env()).save_snapshots;
        assert!(saves(""));
        assert!(saves("[snapshots]\nsave = true"));
        assert!(!saves("[snapshots]\nsave = false"));
        assert!(saves("[ui]\ntheme = \"pink\""), "another problem");
    }

    /// And saves nothing: it may be meant to turn saving off.
    #[test]
    fn wrong_snapshot_key_is_a_problem_with_a_line() {
        for (text, line) in [
            ("[snapshots]\nsafe = false", 2),
            ("\n[snapshots]\nsave = \"no\"", 3),
            ("snapshots = false", 1),
            ("[snapshots]\nsave = false\n[", 3),
        ] {
            let c = parse_config(text, &full_env());
            let lines: Vec<_> = c.problems.iter().map(|p| p.line).collect();
            assert_eq!(lines, [Some(line)], "{text}");
            assert!(!c.save_snapshots, "{text}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn asking_for_the_snapshot_folder_makes_none() {
        let p = snapshot_dir().unwrap();
        let local = std::env::var_os("LOCALAPPDATA").unwrap();
        assert!(p.starts_with(local) && p.ends_with(r"SpaceHunter\Snapshots"));
    }

    #[test]
    fn unknown_theme_is_a_problem() {
        let env = full_env();
        for text in ["theme = 'blue'", "theme = 3", "colour = 'dark'"] {
            let c = parse_config(&format!("[ui]\n{text}\n"), &env);
            assert_eq!(c.theme, ThemeSetting::System);
            assert_eq!(c.problems.len(), 1, "{text}");
            assert_eq!(c.problems[0].line, Some(2));
        }
        assert_eq!(parse_config("ui = 1", &env).problems.len(), 1);
    }

    #[test]
    fn parses_rules_and_protect() {
        let mut env = full_env();
        let c = parse_config(SAMPLE, &env);
        assert!(c.problems.is_empty(), "{:?}", c.problems);
        assert_eq!(c.rules.len(), 1);
        let r = &c.rules[0];
        assert_eq!(r.name, "Unity Library folders");
        assert_eq!(r.risk, RiskLevel::Review);
        assert_eq!(r.rule.paths, vec![r"{volume}\**\Library".to_string()]);
        assert_eq!(r.rule.kind, KindFilter::Dir);
        assert_eq!(r.rule.requires_sibling.as_deref(), Some("ProjectSettings"));
        assert_eq!(r.rule.min_age_days, Some(14));
        // `D:\Photos` is on another Volume; `{user}` is alice.
        assert_eq!(c.protect, vec![u(r"C:\Users\alice\Projects\keep-me")]);

        // Placeholders that expand to several paths give one entry each.
        let c = parse_config("[protect]\npaths = ['{users}/x/../Keep/']\n", &env);
        assert!(c.problems.is_empty(), "{:?}", c.problems);
        assert_eq!(
            c.protect,
            vec![u(r"C:\Users\alice\Keep"), u(r"C:\Users\bob\Keep")]
        );

        // On D:, `D:\Photos` is the one that counts.
        env.volume_root = u("D:");
        let c = parse_config(SAMPLE, &env);
        assert_eq!(c.protect, vec![u(r"D:\Photos")]);
    }

    #[test]
    fn rules_can_use_child_markers() {
        let text = "[[rule]]\nname = 'a'\nrisk = 'review'\npaths = ['{volume}\\**\\env']\n\
                    requires_sibling = '*.{py,toml}'\nrequires_child = ['pyvenv.cfg']\n\
                    without_child = ['src\\main']\n";
        let c = parse_config(text, &full_env());
        assert!(c.problems.is_empty(), "{:?}", c.problems);
        let rule = &c.rules[0].rule;
        assert_eq!(rule.requires_child, ["pyvenv.cfg"]);
        assert_eq!(rule.without_child, [r"src\main"]);
    }

    #[test]
    fn bad_marker_is_a_problem_with_a_line() {
        for bad in [
            r"requires_sibling = 'a\b'",
            "requires_sibling = 'a{b'",
            "requires_child = ['a*']",
            r"requires_child = ['..\a']",
            "without_child = ['']",
            r"nothing_but = ['a\b']",
            "requires_child = 'a'",
            "kind = 'file'\nrequires_child = ['a']",
        ] {
            let text = format!("\n[[rule]]\nname = 'a'\nrisk = 'safe'\npaths = ['C:\\a']\n{bad}");
            let c = parse_config(&text, &full_env());
            assert!(c.rules.is_empty(), "{bad}");
            let lines: Vec<_> = c.problems.iter().map(|p| p.line).collect();
            assert_eq!(lines, [Some(2)], "{bad}");
        }
    }

    #[test]
    fn bad_rule_is_reported_others_load() {
        let text = r#"[[rule]]
name = "one"
risk = "safe"
paths = ['C:\one']

[[rule]]
name = "two"
risk = "spicy"
paths = ['C:\two']

[[rule]]
name = "three"
risk = "expert"
paths = ['C:\three']
"#;
        let c = parse_config(text, &full_env());
        let names: Vec<&str> = c.rules.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["one", "three"]);
        assert_eq!(c.problems.len(), 1, "{:?}", c.problems);
        let line = c.problems[0].line.expect("a line number");
        assert_eq!(line, 6, "the line of that `[[rule]]`");
    }

    #[test]
    fn unknown_rule_keys_are_problems() {
        let text = "[[rule]]\nname = \"a\"\nrisk = \"safe\"\npaths = ['C:\\a']\nscop = \"whole\"\n";
        let c = parse_config(text, &full_env());
        assert!(c.rules.is_empty());
        assert_eq!(c.problems.len(), 1, "{:?}", c.problems);
        assert!(c.problems[0].message.contains("scop"), "{:?}", c.problems);
        assert!(c.problems[0].line.is_some());
    }

    #[test]
    fn pattern_errors_are_problems() {
        for paths in [
            r"['relative\x']",
            r"['{home}\x']",
            r"['C:\a{b']",
            r"['C:\..\x']",
            "[]",
        ] {
            let text = format!("[[rule]]\nname = \"r\"\nrisk = \"safe\"\npaths = {paths}\n");
            let c = parse_config(&text, &full_env());
            assert!(c.rules.is_empty(), "{paths}");
            assert_eq!(c.problems.len(), 1, "{paths}: {:?}", c.problems);
            assert_eq!(c.problems[0].line, Some(1), "{paths}");
        }
    }

    #[test]
    fn duplicate_rule_names_are_problems() {
        let text = r#"[[rule]]
name = "same"
risk = "safe"
paths = ['C:\a']

[[rule]]
name = "same"
risk = "review"
paths = ['C:\b']
"#;
        let c = parse_config(text, &full_env());
        assert_eq!(c.rules.len(), 1);
        assert_eq!(c.rules[0].risk, RiskLevel::Safe);
        assert_eq!(c.problems.len(), 1, "{:?}", c.problems);
        assert!(c.problems[0].message.contains("same"));
        assert!(c.problems[0].line.is_some_and(|l| l >= 6));
    }

    #[test]
    fn protect_problems_are_reported() {
        let text = "[protect]\npaths = [\n  'C:\\keep',\n  'C:\\*.txt',\n  'relative',\n  '{home}\\x',\n  'C:\\..\\x',\n  42,\n]\nextra = 1\n";
        let c = parse_config(text, &full_env());
        assert_eq!(c.protect, vec![u(r"C:\keep")]);
        let lines: Vec<Option<usize>> = c.problems.iter().map(|p| p.line).collect();
        assert_eq!(
            lines,
            [Some(4), Some(5), Some(6), Some(7), Some(8), Some(10)],
            "{:?}",
            c.problems
        );
    }

    #[test]
    fn syntax_errors_are_problems_with_lines() {
        let c = parse_config("[[rule]]\nname = \"a\"\nrisk = \n", &full_env());
        assert!(c.rules.is_empty());
        assert_eq!(c.problems.len(), 1);
        assert_eq!(c.problems[0].line, Some(3), "{:?}", c.problems);

        let c = parse_config("rule = 5\nprotect = 'x'\n", &full_env());
        assert_eq!(c.problems.len(), 2, "{:?}", c.problems);
        let mut lines: Vec<Option<usize>> = c.problems.iter().map(|p| p.line).collect();
        lines.sort();
        assert_eq!(lines, [Some(1), Some(2)]);
    }

    #[test]
    fn unknown_tables_are_ignored() {
        let text = format!("[settings]\ntheme = \"dark\"\n\ntop = 1\n{SAMPLE}");
        let c = parse_config(&text, &full_env());
        assert!(c.problems.is_empty(), "{:?}", c.problems);
        assert_eq!(c.rules.len(), 1);
    }

    /// The template with its settings in use.
    fn uncommented() -> String {
        let line = |l: &str| match l.strip_prefix('#') {
            Some(rest) if !rest.is_empty() && !rest.starts_with(' ') => rest.to_string(),
            _ => l.to_string(),
        };
        let lines: Vec<String> = CONFIG_TEMPLATE.lines().map(line).collect();
        lines.join("\r\n")
    }

    #[test]
    fn template_parses_without_problems() {
        let c = parse_config(CONFIG_TEMPLATE, &full_env());
        assert!(c.problems.is_empty() && c.rules.is_empty() && c.protect.is_empty());
        assert!(c.save_snapshots);
    }

    #[test]
    fn template_example_works_when_uncommented() {
        let text = uncommented();
        let c = parse_config(&text, &full_env());
        assert!(c.problems.is_empty(), "{:?}", c.problems);
        assert_eq!(c.protect, vec![u(r"C:\Users\alice\Projects\keep-me")]);
        let [rule] = &c.rules[..] else {
            panic!("{:?}", c.rules)
        };
        assert_eq!(rule.risk, RiskLevel::Review);
        assert_eq!(rule.rule.kind, KindFilter::Dir);
        assert_eq!(rule.rule.min_age_days, Some(14));
        assert!(rule.rule.requires_sibling.is_some());
        // Every key is explained.
        assert!(!c.save_snapshots);
        for key in ["theme", "save", "paths", "name", "risk", "scope", "kind"] {
            let line = format!("\n{key} = ");
            assert!(text.contains(&line), "{key}");
        }
    }

    #[test]
    fn empty_text_is_empty_config() {
        for text in ["", "   \n\n# just a comment\n"] {
            let c = parse_config(text, &full_env());
            assert!(c.rules.is_empty() && c.protect.is_empty() && c.problems.is_empty());
        }
    }
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;
    use std::path::PathBuf;

    fn temp_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sh-config-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn config_dir_prefers_writable_exe_dir() {
        let a = temp_dir("a");
        let b = temp_dir("b");
        let missing = a.join("missing");
        let file = a.join("not-a-dir");
        std::fs::write(&file, b"x").unwrap();
        assert_eq!(
            first_writable(&[missing.clone(), file.clone(), b.clone(), a.clone()]),
            Some(b.clone())
        );
        assert_eq!(first_writable(&[a.clone(), b.clone()]), Some(a.clone()));
        assert_eq!(first_writable(&[missing]), None);
        // A probe left over from a crash does not make a folder look read-only.
        std::fs::write(b.join(PROBE_FILE), b"").unwrap();
        assert_eq!(first_writable(std::slice::from_ref(&b)), Some(b.clone()));
        for d in [&a, &b] {
            assert!(!d.join(PROBE_FILE).exists());
        }
        let _ = std::fs::remove_dir_all(&a);
        let _ = std::fs::remove_dir_all(&b);
    }

    #[test]
    fn create_config_never_replaces() {
        let d = temp_dir("create");
        let path = create_config(&d).unwrap();
        assert_eq!(path, d.join(CONFIG_FILE));
        let c = load_config(&d, &crate::cleanup::env::tests::full_env());
        assert!(c.problems.is_empty(), "{:?}", c.problems);
        std::fs::write(&path, "mine").unwrap();
        let e = create_config(&d).unwrap_err();
        assert_eq!(e.kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read(&path).unwrap(), b"mine");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn load_config_reads_the_file_or_nothing() {
        let d = temp_dir("load");
        let env = crate::cleanup::env::tests::full_env();
        let c = load_config(&d, &env);
        assert!(c.rules.is_empty() && c.problems.is_empty());
        std::fs::write(
            d.join(CONFIG_FILE),
            "[[rule]]\nname = \"a\"\nrisk = \"safe\"\npaths = ['C:\\a']\n",
        )
        .unwrap();
        let c = load_config(&d, &env);
        assert_eq!(c.rules.len(), 1, "{:?}", c.problems);
        std::fs::write(d.join(CONFIG_FILE), b"\xff\xfe").unwrap();
        let c = load_config(&d, &env);
        assert_eq!(c.problems.len(), 1);
        assert!(!c.save_snapshots);
        let _ = std::fs::remove_dir_all(&d);
    }
}
