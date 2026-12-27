//! Built-in Categories and the rule shape they share with Custom Rules.
//!
//! The built-in Categories, with their names and descriptions, live in
//! `categories.toml`, so the UI reads its strings from one place. A
//! Category's table holds its own keys plus the [`Rule`] keys; a Custom Rule
//! in `space-hunter.toml` has the same shape with `name` and `risk` only.

use std::collections::HashSet;
use std::sync::OnceLock;

use serde::Deserialize;

use super::pattern::{NamePattern, child_names};
use super::{Disposal, RiskLevel, Scope};

/// Which kinds of entry a rule matches.
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum KindFilter {
    #[default]
    Any,
    File,
    Dir,
}

/// What a Category or Custom Rule matches.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    /// Templates: placeholders (see `Environment::expand`), then a glob.
    pub paths: Vec<String>,
    #[serde(default = "Scope::whole")]
    pub scope: Scope,
    #[serde(default)]
    pub kind: KindFilter,
    /// By last write; for a folder, the newest file in its subtree.
    pub min_age_days: Option<u32>,
    /// A name, or a pattern for one, that must exist next to the match, such
    /// as `package.json` or `*.csproj`.
    pub requires_sibling: Option<String>,
    /// Each must exist inside the match: a name, or a short path such as
    /// `cache\download`.
    #[serde(default)]
    pub requires_child: Vec<String>,
    /// None of these may exist inside the match.
    #[serde(default)]
    pub without_child: Vec<String>,
    /// Names, or patterns for them. With any, nothing else may be directly
    /// inside the match: for a store in a folder that could have other use.
    #[serde(default)]
    pub nothing_but: Vec<String>,
}

impl Rule {
    /// Reads the rule keys left in a table once the owner's own keys (a
    /// Category's or a Custom Rule's) are taken out. Unknown keys are errors.
    pub(crate) fn from_table(table: toml::Table) -> Result<Rule, toml::de::Error> {
        let rule: Rule = table.try_into()?;
        rule.check_markers().map_err(serde::de::Error::custom)?;
        Ok(rule)
    }

    /// A marker that can't be one is a mistake to report, not a rule that
    /// silently finds nothing.
    fn check_markers(&self) -> Result<(), String> {
        if let Some(name) = &self.requires_sibling {
            NamePattern::parse(name).map_err(|e| format!("requires_sibling `{name}`: {e}"))?;
        }
        for (key, paths) in [
            ("requires_child", &self.requires_child),
            ("without_child", &self.without_child),
        ] {
            if self.kind == KindFilter::File && !paths.is_empty() {
                return Err(format!("`{key}` needs a folder, but `kind` is \"file\""));
            }
            for path in paths {
                child_names(path).map_err(|e| format!("{key} `{path}`: {e}"))?;
            }
        }
        if self.kind == KindFilter::File && !self.nothing_but.is_empty() {
            return Err("`nothing_but` needs a folder, but `kind` is \"file\"".to_string());
        }
        for name in &self.nothing_but {
            NamePattern::parse(name).map_err(|e| format!("nothing_but `{name}`: {e}"))?;
        }
        Ok(())
    }

    /// Whether only a folder can match.
    pub(crate) fn folders_only(&self) -> bool {
        self.kind == KindFilter::Dir || self.scope == Scope::Contents || self.looks_inside()
    }

    /// Whether what is inside decides about a match.
    pub(crate) fn looks_inside(&self) -> bool {
        !self.requires_child.is_empty()
            || !self.without_child.is_empty()
            || !self.nothing_but.is_empty()
    }
}

/// What running a Category does.
#[derive(Clone, Debug)]
pub enum CategoryAction {
    /// Disposes of the entries the rule matches.
    Paths(Rule),
    /// Empties the Recycle Bin through the shell.
    EmptyRecycleBin,
    /// Runs DISM component store cleanup.
    ComponentStoreCleanup,
}

/// A built-in, named kind of Removable space with a fixed Risk Level.
#[derive(Clone, Debug)]
pub struct Category {
    pub id: String,
    pub name: String,
    pub group: String,
    pub description: String,
    pub risk: RiskLevel,
    /// Needs admin to run (a UI hint; the run re-checks).
    pub elevated: bool,
    /// Backup and restore privileges are enabled while it runs (R18).
    pub system_owned: bool,
    /// Deleted permanently whatever its Risk Level, after the user confirms (R18).
    pub always_delete: bool,
    /// Lowercase exe names; the plan warns while one of them runs.
    pub warn_if_running: Vec<String>,
    /// Where it is written that this folder is what the Category takes it
    /// for (R100). For whoever maintains the table; the app doesn't show it.
    pub source: Vec<String>,
    pub action: CategoryAction,
}

impl Category {
    /// What running this Category does by default (ADR 0005, R18).
    pub fn disposal(&self) -> Disposal {
        match self.action {
            CategoryAction::Paths(_) if self.always_delete => Disposal::Delete,
            CategoryAction::Paths(_) => self.risk.default_disposal(),
            CategoryAction::EmptyRecycleBin | CategoryAction::ComponentStoreCleanup => {
                Disposal::Command
            }
        }
    }
}

/// A user-defined rule from `space-hunter.toml`.
#[derive(Clone, Debug, PartialEq)]
pub struct CustomRule {
    pub name: String,
    pub risk: RiskLevel,
    pub rule: Rule,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ActionKind {
    #[default]
    Paths,
    EmptyRecycleBin,
    ComponentStoreCleanup,
}

#[derive(Deserialize)]
struct CategoryDef {
    id: String,
    name: String,
    group: String,
    description: String,
    risk: RiskLevel,
    source: Vec<String>,
    #[serde(default)]
    elevated: bool,
    #[serde(default)]
    system_owned: bool,
    #[serde(default)]
    always_delete: bool,
    #[serde(default)]
    warn_if_running: Vec<String>,
    #[serde(default)]
    action: ActionKind,
    /// Every other key: the rule, checked by [`Rule::from_table`].
    #[serde(flatten)]
    rule: toml::Table,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CategoryFile {
    category: Vec<CategoryDef>,
}

fn parse_categories(text: &str) -> Result<Vec<Category>, String> {
    let file: CategoryFile = toml::from_str(text).map_err(|e| e.to_string())?;
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(file.category.len());
    for def in file.category {
        let id = def.id;
        if !seen.insert(id.clone()) {
            return Err(format!("duplicate category id `{id}`"));
        }
        let action = match def.action {
            ActionKind::Paths => {
                let rule = Rule::from_table(def.rule).map_err(|e| format!("`{id}`: {e}"))?;
                if rule.paths.is_empty() {
                    return Err(format!("`{id}`: no paths"));
                }
                CategoryAction::Paths(rule)
            }
            kind => {
                if let Some(key) = def.rule.keys().next() {
                    return Err(format!("`{id}`: a command takes no `{key}`"));
                }
                match kind {
                    ActionKind::EmptyRecycleBin => CategoryAction::EmptyRecycleBin,
                    _ => CategoryAction::ComponentStoreCleanup,
                }
            }
        };
        out.push(Category {
            id,
            name: def.name,
            group: def.group,
            description: def.description,
            risk: def.risk,
            elevated: def.elevated,
            system_owned: def.system_owned,
            always_delete: def.always_delete,
            warn_if_running: def
                .warn_if_running
                .into_iter()
                .map(|s| s.to_lowercase())
                .collect(),
            source: def.source,
            action,
        });
    }
    Ok(out)
}

/// The built-in Categories, parsed once from the embedded `categories.toml`.
/// A malformed table is a bug caught by this module's tests.
pub fn builtin_categories() -> &'static [Category] {
    static CATEGORIES: OnceLock<Vec<Category>> = OnceLock::new();
    CATEGORIES.get_or_init(|| {
        parse_categories(include_str!("categories.toml"))
            .unwrap_or_else(|e| panic!("built-in categories.toml: {e}"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cleanup::env::tests::full_env;
    use crate::cleanup::{Pattern, RiskLevel};

    #[test]
    fn builtin_categories_parse() {
        let cats = builtin_categories();
        assert!(!cats.is_empty());
        let mut ids: Vec<&str> = cats.iter().map(|c| c.id.as_str()).collect();
        ids.sort_unstable();
        let n = ids.len();
        ids.dedup();
        assert_eq!(ids.len(), n, "duplicate ids");
        let env = full_env();
        for c in cats {
            assert!(!c.name.is_empty() && !c.description.is_empty(), "{}", c.id);
            if let CategoryAction::Paths(rule) = &c.action {
                assert!(!rule.paths.is_empty(), "{}", c.id);
                for t in &rule.paths {
                    let expanded = env.expand(t).unwrap();
                    assert!(!expanded.is_empty(), "{} {t}", c.id);
                    for p in expanded {
                        Pattern::parse(&p).unwrap_or_else(|e| panic!("{}: {p}: {e}", c.id));
                    }
                }
            }
        }
    }

    /// Whatever a variable points at, it is not emptied for its name alone.
    #[test]
    fn a_variable_is_never_emptied_without_a_marker() {
        for c in builtin_categories() {
            let CategoryAction::Paths(rule) = &c.action else {
                continue;
            };
            for t in rule.paths.iter().filter(|t| t.starts_with("{env:")) {
                let below = t.split_once('}').unwrap().1.trim_start_matches('\\');
                let named = below
                    .split('\\')
                    .any(|s| s.contains(|c: char| c.is_alphabetic()));
                let marked = rule.requires_sibling.is_some() || !rule.requires_child.is_empty();
                assert!(named || marked, "{}: {t}", c.id);
            }
        }
    }

    fn get(id: &str) -> &'static Category {
        builtin_categories().iter().find(|c| c.id == id).unwrap()
    }

    #[test]
    fn builtin_risks_and_disposals() {
        let old = get("windows.old");
        assert_eq!(old.risk, RiskLevel::Review);
        assert!(old.always_delete && old.system_owned && old.elevated);
        assert_eq!(old.disposal(), Disposal::Delete);
        let cs = get("windows.component_store");
        assert_eq!(cs.risk, RiskLevel::Expert);
        assert!(matches!(cs.action, CategoryAction::ComponentStoreCleanup));
        assert_eq!(cs.disposal(), Disposal::Command);
        let bin = get("windows.recycle_bin");
        assert!(matches!(bin.action, CategoryAction::EmptyRecycleBin));
        assert_eq!(get("windows.old_installers").disposal(), Disposal::Recycle);
        assert_eq!(get("browser.chrome").warn_if_running, vec!["chrome.exe"]);
        let CategoryAction::Paths(temp) = &get("windows.temp.user").action else {
            panic!("temp is a Paths action");
        };
        assert_eq!(temp.scope, Scope::Contents);
        assert_eq!(temp.min_age_days, Some(1));
        let CategoryAction::Paths(nm) = &get("dev.node_modules").action else {
            panic!("node_modules is a Paths action");
        };
        assert_eq!(nm.kind, KindFilter::Dir);
        assert_eq!(nm.scope, Scope::Whole);
        assert_eq!(nm.requires_sibling.as_deref(), Some("package.json"));
    }

    #[test]
    fn every_category_has_source_risk_and_text() {
        for c in builtin_categories() {
            assert!(!c.source.is_empty(), "{}", c.id);
            for s in &c.source {
                assert!(
                    s.starts_with("https://") && !s.contains(' '),
                    "{}: {s}",
                    c.id
                );
            }
            assert!(c.description.ends_with('.'), "{}", c.id);
            assert!(c.name.len() <= 40, "{}", c.id);
            for exe in &c.warn_if_running {
                assert!(exe.ends_with(".exe"), "{}: {exe}", c.id);
            }
        }
    }

    #[test]
    fn running_app_is_named() {
        let named = |id: &str| {
            let c = builtin_categories().iter().find(|c| c.id == id);
            c.unwrap().warn_if_running.clone()
        };
        for (id, exes) in [
            ("app.teams", &["ms-teams.exe", "teams.exe"][..]),
            ("app.discord", &["discord.exe"]),
            ("app.slack", &["slack.exe"]),
            ("app.vscode", &["code.exe"]),
            ("ai.ollama", &["ollama.exe", "ollama app.exe"]),
            ("ai.lm_studio", &["lm studio.exe"]),
            ("dev.unity_library", &["unity.exe"]),
            ("dev.unreal_derived", &["unrealeditor.exe"]),
        ] {
            assert_eq!(named(id), exes, "{id}");
        }
    }

    /// A change of a Risk Level is a change of this list. Safe is deleted for
    /// good, so nothing of the user may be in it (R101).
    #[test]
    fn risk_of_every_category_is_as_ruled() {
        const REVIEW: [&str; 16] = [
            "windows.old",
            "windows.old_installers",
            "ai.hf_shared",
            "ai.hf_models",
            "ai.ollama",
            "ai.lm_studio",
            "ai.torch_hub",
            "dev.dotnet_bin",
            "dev.maven_target",
            "dev.maven_repo",
            "dev.flutter_build",
            "dev.gradle_build",
            "dev.cmake_build",
            "dev.python_venv",
            "dev.pub_cache",
            "dev.unity_library",
        ];
        const SAFE: [&str; 38] = [
            "windows.temp.user",
            "windows.temp.system",
            "windows.recycle_bin",
            "windows.update_cache",
            "windows.delivery_optimization",
            "windows.crash_dumps",
            "windows.memory_dump",
            "windows.error_reports",
            "windows.thumbnail_cache",
            "graphics.directx",
            "graphics.nvidia",
            "graphics.intel",
            "browser.chrome",
            "browser.edge",
            "browser.brave",
            "browser.firefox",
            "app.teams",
            "app.discord",
            "app.slack",
            "app.vscode",
            "ai.hf_transfer",
            "dev.node_modules",
            "dev.cargo_target",
            "dev.npm_cache",
            "dev.pnpm_store",
            "dev.yarn_cache",
            "dev.pip_cache",
            "dev.nuget_cache",
            "dev.gradle_cache",
            "dev.dotnet_obj",
            "dev.go_build",
            "dev.go_modules",
            "dev.cargo_registry",
            "dev.unreal_derived",
            "dev.terraform",
            "dev.playwright",
            "dev.test_browsers",
            "dev.electron_cache",
        ];
        let of = |risk: RiskLevel| -> Vec<&str> {
            let some = builtin_categories().iter().filter(|c| c.risk == risk);
            some.map(|c| &c.id[..]).collect()
        };
        assert_eq!(of(RiskLevel::Review), REVIEW);
        assert_eq!(of(RiskLevel::Safe), SAFE);
        assert_eq!(of(RiskLevel::Expert), ["windows.component_store"]);
        for c in builtin_categories().iter().filter(|c| !c.always_delete) {
            let expected = match (&c.action, c.risk) {
                (CategoryAction::Paths(_), RiskLevel::Safe) => Disposal::Delete,
                (CategoryAction::Paths(_), _) => Disposal::Recycle,
                _ => Disposal::Command,
            };
            assert_eq!(c.disposal(), expected, "{}", c.id);
        }
    }

    #[test]
    fn groups_stay_together_in_the_file() {
        let mut groups: Vec<&str> = builtin_categories().iter().map(|c| &c.group[..]).collect();
        groups.dedup();
        assert_eq!(
            groups,
            [
                "Windows",
                "Graphics",
                "Browsers",
                "Apps",
                "AI models",
                "Developer"
            ]
        );
    }

    /// The last name of each path, which is what goes.
    #[test]
    fn no_path_names_a_login_or_a_setting() {
        const KEPT: [&str; 22] = [
            "Cookies",
            "Network",
            "Login Data",
            "Local Storage",
            "IndexedDB",
            "Preferences",
            "credentials.toml",
            "config.toml",
            "token",
            "stored_tokens",
            "server.json",
            "id_ed25519",
            "Saved",
            "User",
            "Backups",
            "Workspaces",
            "User Data",
            "EBWebView",
            ".ollama",
            ".cargo",
            ".m2",
            ".terraform",
        ];
        let env = full_env();
        for c in builtin_categories() {
            let CategoryAction::Paths(rule) = &c.action else {
                continue;
            };
            for path in rule.paths.iter().flat_map(|t| env.expand(t).unwrap()) {
                let (above, _) = path.rsplit_once('\\').unwrap();
                let pattern = Pattern::parse(&path).unwrap();
                // Where the last name may be anything, others decide.
                if path.ends_with(r"\*") {
                    continue;
                }
                for name in KEPT {
                    let kept: Vec<u16> = format!("{}\\{name}", above.replace("**", "p"))
                        .encode_utf16()
                        .collect();
                    assert!(!pattern.matches(&kept), "{}: {name}", c.id);
                }
            }
        }
    }

    /// Whichever runs first, the other one still finds its marker.
    #[test]
    fn no_marker_is_another_categorys_target() {
        let rules = || {
            builtin_categories().iter().filter_map(|c| match &c.action {
                CategoryAction::Paths(rule) => Some((&c.id, rule)),
                _ => None,
            })
        };
        for (id, rule) in rules() {
            let Some(sibling) = &rule.requires_sibling else {
                continue;
            };
            // A name the pattern stands for, next to a project folder.
            let name = sibling
                .replace("{csproj,fsproj,vbproj}", "csproj")
                .replace("{,.kts}", ".kts")
                .replace('*', "App");
            let marker: Vec<u16> = format!(r"C:\p\{name}").encode_utf16().collect();
            assert!(
                super::super::pattern::NamePattern::parse(sibling)
                    .unwrap()
                    .matches(&name.encode_utf16().collect::<Vec<_>>())
            );
            for (other, r) in rules() {
                for path in r.paths.iter().flat_map(|t| full_env().expand(t).unwrap()) {
                    let pattern = Pattern::parse(&path).unwrap();
                    assert!(!pattern.matches(&marker), "{id}: {other} takes {name}");
                }
            }
        }
    }

    #[test]
    fn rule_defaults_whole_and_any() {
        let rule = Rule::from_table(toml::from_str(r"paths = ['C:\x']").unwrap()).unwrap();
        assert_eq!(rule.scope, Scope::Whole);
        assert_eq!(rule.kind, KindFilter::Any);
        assert_eq!(rule.min_age_days, None);
    }

    #[test]
    fn rule_rejects_unknown_fields() {
        let table = toml::from_str("paths = ['C:\\\\x']\nscop = \"whole\"").unwrap();
        assert!(Rule::from_table(table).is_err());
        assert!(
            parse_categories(
                "[[category]]\nid = 'a'\nname = 'A'\ngroup = 'G'\ndescription = 'd'\nsource = []\n\
             risk = 'safe'\npaths = ['C:\\\\x']\nscop = 'whole'"
            )
            .is_err()
        );
    }

    #[test]
    fn command_categories_take_no_rule_fields() {
        assert!(
            parse_categories(
                "[[category]]\nid = 'a'\nname = 'A'\ngroup = 'G'\ndescription = 'd'\nsource = []\n\
             risk = 'safe'\naction = 'empty_recycle_bin'\npaths = ['C:\\\\x']"
            )
            .is_err()
        );
    }
}
