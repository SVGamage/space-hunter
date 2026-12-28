//! Signs a draft release, so that the app can update to it (R155, R157).
//! Only the owner can run this, with their own key. `ssh-keygen` asks for
//! its password; nothing here sees either.

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use serde_json::Value;
use sha2::{Digest, Sha256};
use space_hunter_core::update::keys::KEYS;
use space_hunter_core::update::signature::{BEGIN, NAMESPACE};
use space_hunter_core::update::{Machine, Notice, Offered, Version, read};

use crate::{dist, pe};

const REPO: &str = "SVGamage/space-hunter";
const MACHINES: [(Machine, u16); 2] = [(Machine::Arm64, pe::ARM64), (Machine::X64, pe::X64)];

pub fn sign(tag: &str, key: &str) {
    if let Err(e) = try_sign(tag, key) {
        eprintln!("sign failed: {e}");
        std::process::exit(1);
    }
}

fn try_sign(tag: &str, key: &str) -> Result<(), String> {
    // The keys that the released app knows are the ones in this checkout.
    dist::version_matches(tag, dist::VERSION)?;
    dist::enough_keys(KEYS)?;
    let commit = this_commit(Path::new("."))?;
    let since = last_signed(Path::new("."))?;
    println!("Since the last release that was signed on this PC:\n");
    println!("{}", new_commits(Path::new("."), &since, &commit)?);
    if !yes("Do you know all of these commits?")? {
        return Err("nothing was signed".into());
    }
    if !Path::new(key).is_file() {
        return Err(format!("there is no key at {key}"));
    }
    let release = gh(&["release", "view", tag, "--json", "isDraft,body,assets"])?;
    let release: Value = serde_json::from_str(&release).map_err(|e| e.to_string())?;
    if release["isDraft"] != true {
        return Err(format!(
            "{tag} is published already, and a release never changes"
        ));
    }

    let folder = std::env::temp_dir().join(format!("space-hunter-sign-{}", std::process::id()));
    std::fs::create_dir(&folder).map_err(|e| format!("cannot make a folder: {e}"))?;
    let result = in_folder(
        (tag, &commit),
        key,
        &folder,
        release["body"].as_str().unwrap_or_default(),
    );
    let _ = std::fs::remove_dir_all(&folder);
    result?;
    git(Path::new("."), &["update-ref", SIGNED, &commit])?;
    println!("The next release is compared with this one: {SIGNED} is {commit}");
    Ok(())
}

/// Names the commit of the last release that was signed. Only this PC has it:
/// `git fetch` doesn't bring it, so whoever gets into the account on GitHub
/// can't move it, as they could a tag.
const SIGNED: &str = "refs/space-hunter/signed";

fn git(folder: &Path, args: &[&str]) -> Result<String, String> {
    let git = &mut Command::new("git");
    run(git.current_dir(folder).args(args).stdout(Stdio::piped()))
}

fn last_signed(folder: &Path) -> Result<String, String> {
    let commit = git(folder, &["for-each-ref", "--format=%(objectname)", SIGNED])?;
    match commit.trim() {
        "" => Err(format!(
            "this PC doesn't know the last signed release: see \"What is new\" in \
             docs/releasing.md, and set {SIGNED} yourself"
        )),
        commit => Ok(commit.into()),
    }
}

/// Every commit after `since` up to `commit`, one a line, and the files that
/// they change together. Merges too, because one can hold changes of its own.
fn new_commits(folder: &Path, since: &str, commit: &str) -> Result<String, String> {
    if git(folder, &["merge-base", since, commit])?.trim() != since {
        return Err(format!(
            "{commit} doesn't come after {since}, the last release signed here"
        ));
    }
    let range = format!("{since}..{commit}");
    let format = "--format=%h %ad %an, by %cn: %s";
    let log = git(
        folder,
        &["log", "--no-color", "--date=short", format, &range],
    )?;
    let files = git(folder, &["diff", "--no-color", "--stat=100", since, commit])?;
    Ok(harmless(&format!("{log}\n{files}")))
}

/// Without what could hide a line in a terminal: others write these texts.
fn harmless(text: &str) -> String {
    let odd = |c: char| {
        c != '\n'
            && (c.is_control()
                || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
    };
    text.replace(odd, "\u{fffd}")
}

/// The commit of the checkout in `folder`, which must not differ from it.
/// Files that git doesn't know may be there.
fn this_commit(folder: &Path) -> Result<String, String> {
    let status = ["status", "--porcelain", "--untracked-files=no"];
    if !git(folder, &status)?.is_empty() {
        return Err("a release is only signed from a folder without changes".into());
    }
    Ok(git(folder, &["rev-parse", "HEAD"])?.trim().into())
}

/// What `gh` has to find out about a file: that this repository's workflow
/// built it from this tag, and from this commit. A tag can be moved by whoever
/// gets into the account on GitHub, and that must not be enough for a
/// signature. Neither may a machine of their own that took the job: GitHub
/// writes into the proof where it was made, which is where the file was built.
fn proof<'a>(file: &'a str, source: &'a str, signer: &'a str, commit: &'a str) -> [&'a str; 12] {
    [
        "attestation",
        "verify",
        file,
        "--repo",
        REPO,
        "--source-ref",
        source,
        "--source-digest",
        commit,
        "--signer-workflow",
        signer,
        "--deny-self-hosted-runners",
    ]
}

fn in_folder(
    (tag, commit): (&str, &str),
    key: &str,
    folder: &Path,
    body: &str,
) -> Result<(), String> {
    let path = |name: &str| folder.join(name).to_string_lossy().into_owned();
    let into = folder.to_string_lossy().into_owned();
    gh(&["release", "download", tag, "--dir", &into])?;
    let sums = std::fs::read_to_string(path("SHA256SUMS")).map_err(|e| e.to_string())?;
    let mut files = Vec::new();
    for (machine, processor) in MACHINES {
        let name = machine.file();
        let bytes = std::fs::read(path(name)).map_err(|e| format!("{name}: {e}"))?;
        let wrong = dist::problems(&bytes, processor);
        if !wrong.is_empty() {
            return Err(format!("{name}: {}", wrong.join(", ")));
        }
        let sha256: [u8; 32] = Sha256::digest(&bytes).into();
        if !is_listed(&sums, name, &sha256) {
            return Err(format!("{name} is not what SHA256SUMS says"));
        }
        let (source, signer) = (
            format!("refs/tags/{tag}"),
            format!("{REPO}/.github/workflows/release.yml"),
        );
        gh(&proof(&path(name), &source, &signer, commit)).map_err(|e| {
            format!("{name} was not built by GitHub from {tag} and this folder's {commit}: {e}")
        })?;
        println!("{name}: built by GitHub from {tag}, which is {commit}");
        files.push(Offered {
            machine,
            size: bytes.len() as u64,
            sha256,
        });
    }

    let changelog = std::fs::read_to_string("CHANGELOG.md").map_err(|e| e.to_string())?;
    let (date, notes) = section(&changelog, dist::VERSION)
        .ok_or("CHANGELOG.md has no section with a date for this version")?;
    let notice = Notice {
        version: Version::parse(dist::VERSION).ok_or("the version can't be read")?,
        date,
        files,
        notes,
    };
    let text = notice
        .text()
        .filter(|t| !t.contains(BEGIN))
        .ok_or("the notes have characters that the app would not show")?;
    println!("\n{text}");
    if !yes("Sign this?")? {
        return Err("nothing was signed".into());
    }

    let file = path("update.txt");
    std::fs::write(&file, &text).map_err(|e| e.to_string())?;
    // It asks for the password in this window.
    run(Command::new("ssh-keygen").args(["-Y", "sign", "-f", key, "-n", NAMESPACE, &file]))?;
    let signature = std::fs::read_to_string(format!("{file}.sig")).map_err(|e| e.to_string())?;
    let signed = text + &signature.replace("\r\n", "\n");
    // As the app will.
    if read(signed.as_bytes(), KEYS).as_ref() != Ok(&notice) {
        return Err("the app would refuse this: is it one of the keys in update/keys.rs?".into());
    }
    std::fs::write(&file, signed).map_err(|e| e.to_string())?;
    gh(&["release", "upload", tag, &file, "--clobber"])?;

    let notes = path("notes");
    std::fs::write(&notes, without_reminder(body)).map_err(|e| e.to_string())?;
    gh(&["release", "edit", tag, "--draft", "--notes-file", &notes])?;
    println!("{tag} is signed. It is still a draft: publish it when it is tried.");
    Ok(())
}

/// Whether `sums`, as `sha256sum` writes them, has this file with this hash.
fn is_listed(sums: &str, name: &str, sha256: &[u8; 32]) -> bool {
    let hash: String = sha256.iter().map(|b| format!("{b:02x}")).collect();
    sums.lines().any(|line| line == format!("{hash}  {name}"))
}

/// Date and text of a version's section, headed `## 0.7.0 (2026-12-30)`.
fn section(changelog: &str, version: &str) -> Option<(String, String)> {
    let changelog = changelog.replace("\r\n", "\n");
    let start = format!("## {version} (");
    let mut lines = changelog.lines().skip_while(|l| !l.starts_with(&start));
    let date = lines.next()?.strip_prefix(&start)?.strip_suffix(')')?;
    let text: Vec<&str> = lines.take_while(|l| !l.starts_with("## ")).collect();
    let text = text.join("\n").trim().to_string();
    (!text.is_empty()).then(|| (date.into(), text))
}

/// The workflow starts the notes of a draft with this line.
const REMINDER: &str = "**Not signed yet: see docs/releasing.md.**";

fn without_reminder(notes: &str) -> &str {
    notes
        .trim_start()
        .strip_prefix(REMINDER)
        .unwrap_or(notes)
        .trim_start()
}

fn yes(question: &str) -> Result<bool, String> {
    print!("{question} [y/N] ");
    std::io::stdout().flush().map_err(|e| e.to_string())?;
    let mut answer = String::new();
    std::io::stdin()
        .read_line(&mut answer)
        .map_err(|e| e.to_string())?;
    Ok(answer.trim().eq_ignore_ascii_case("y"))
}

fn gh(args: &[&str]) -> Result<String, String> {
    // Not the repository of the folder, which may be a fork.
    let command = &mut Command::new("gh");
    run(command
        .args(args)
        .env("GH_REPO", REPO)
        .stdout(Stdio::piped()))
}

/// What the program writes, if that isn't shown.
fn run(command: &mut Command) -> Result<String, String> {
    let name = command.get_program().to_string_lossy().into_owned();
    let child = command
        .spawn()
        .map_err(|e| format!("cannot run {name}: {e}"))?;
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(format!("{name} ended with {}", out.status))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_section_of_a_version() {
        let log = "# C\r\n\r\n## 0.8.0 (2027-01-15)\r\n\r\nNew:\r\n- a\r\n\r\n## 0.7.0 (2026-12-30)\r\n\r\nb\r\n";
        let found = |v: &str| section(log, v);
        assert_eq!(
            found("0.8.0"),
            Some(("2027-01-15".into(), "New:\n- a".into()))
        );
        assert_eq!(found("0.7.0"), Some(("2026-12-30".into(), "b".into())));
        assert_eq!(found("0.7"), None);
        assert_eq!(section("## 0.9.0\n\na", "0.9.0"), None, "without a date");
        assert_eq!(section("## 0.9.0 (2027-01-15)\n", "0.9.0"), None, "empty");
    }

    /// Before the tag, because a tag is never made twice.
    #[test]
    fn the_notes_of_this_version_can_be_signed() {
        let log = std::fs::read_to_string("../CHANGELOG.md").unwrap();
        for version in ["0.6.0", dist::VERSION] {
            let (date, notes) = section(&log, version).expect(version);
            let notice = Notice {
                version: Version::parse(version).unwrap(),
                date,
                files: Vec::new(),
                notes,
            };
            assert!(notice.text().is_some(), "{version}");
        }
    }

    #[test]
    fn signs_only_what_was_built_from_this_commit() {
        let proof = proof("a.exe", "refs/tags/v1", "w.yml", "abc");
        let after = |option: &str| {
            let at = proof.iter().position(|a| *a == option).unwrap();
            proof[at + 1]
        };
        assert_eq!(after("--source-digest"), "abc");
        assert_eq!(after("--source-ref"), "refs/tags/v1");
        assert_eq!(after("--signer-workflow"), "w.yml");
        assert_eq!(after("--repo"), REPO);
        assert!(proof.contains(&"--deny-self-hosted-runners"));
        // Which says something about the file only if the job that builds it
        // makes the proof.
        let workflow = std::fs::read_to_string("../.github/workflows/release.yml").unwrap();
        let build = workflow.split("\n  build:").nth(1).unwrap();
        let build = build.split("\n  draft:").next().unwrap();
        assert!(build.contains("xtask -- dist") && build.contains("uses: actions/attest@"));
        assert_eq!(workflow.matches("uses: actions/attest@").count(), 1);
        assert_eq!(build.matches("runs-on:").count(), 1, "one job");
    }

    #[test]
    fn unknown_commits_are_named() {
        let folder = std::env::temp_dir().join(format!("space-hunter-new-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let commit = |name: &str, text: &str, says: &str| {
            std::fs::write(folder.join(name), text).unwrap();
            git(&folder, &["add", name]).unwrap();
            let who = format!("user.name={says}");
            let mail = "user.email=a@example.invalid";
            let signs = "commit.gpgsign=false";
            let args = [
                "-c", &who, "-c", mail, "-c", signs, "commit", "-q", "-m", says,
            ];
            git(&folder, &args).unwrap();
            git(&folder, &["rev-parse", "HEAD"])
                .unwrap()
                .trim()
                .to_string()
        };
        git(&folder, &["init", "-q"]).unwrap();
        let first = commit("a", "1", "owner");
        let unset = last_signed(&folder);
        git(&folder, &["update-ref", SIGNED, &first]).unwrap();
        let since = last_signed(&folder).unwrap();
        // It tries to wipe its own line.
        let second = commit("evil.rs", "x", "stranger\u{1b}[2K");
        let new = new_commits(&folder, &since, &second);
        let backwards = new_commits(&folder, &second, &first);
        std::fs::remove_dir_all(&folder).unwrap();
        assert!(unset.is_err());
        assert_eq!(since, first);
        let new = new.unwrap();
        assert!(new.contains("stranger\u{fffd}[2K") && new.contains("evil.rs"));
        assert!(!new.contains("owner") && !new.contains('\u{1b}'), "{new}");
        assert!(backwards.is_err());
    }

    #[test]
    fn a_folder_with_changes_signs_nothing() {
        let folder = std::env::temp_dir().join(format!("space-hunter-git-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let git = |args: &[&str]| {
            let who = ["-c", "user.name=a", "-c", "user.email=a@example.invalid"];
            let signs = ["-c", "commit.gpgsign=false"];
            let git = &mut Command::new("git");
            git.current_dir(&folder).args(who).args(signs).args(args);
            run(git.stdout(Stdio::piped())).unwrap()
        };
        git(&["init", "-q"]);
        std::fs::write(folder.join("a"), "1").unwrap();
        git(&["add", "a"]);
        git(&["commit", "-q", "-m", "a"]);
        let clean = this_commit(&folder);
        std::fs::write(folder.join("b"), "unknown to git").unwrap();
        let unknown = this_commit(&folder);
        std::fs::write(folder.join("a"), "22").unwrap();
        let changed = this_commit(&folder);
        std::fs::remove_dir_all(&folder).unwrap();
        assert_eq!(clean.as_ref().map(String::len), Ok(40));
        assert_eq!(unknown, clean);
        assert!(changed.is_err());
    }

    #[test]
    fn a_file_must_be_listed_with_its_hash() {
        let sums = format!("{}  a.exe\n{}  b.exe\n", "01".repeat(32), "02".repeat(32));
        assert!(is_listed(&sums, "a.exe", &[1; 32]));
        assert!(!is_listed(&sums, "a.exe", &[2; 32]));
        assert!(!is_listed(&sums, "c.exe", &[1; 32]));
    }

    #[test]
    fn the_workflow_writes_the_reminder_that_is_removed() {
        let workflow = std::fs::read_to_string("../.github/workflows/release.yml").unwrap();
        assert!(workflow.contains(REMINDER));
        assert_eq!(
            without_reminder(&format!("{REMINDER}\r\n\r\nNew\n")),
            "New\n"
        );
        assert_eq!(without_reminder("New\n"), "New\n");
    }

    /// The whole way with a key made for the moment, except GitHub.
    #[test]
    fn what_ssh_keygen_signs_the_app_can_read() {
        let folder = std::env::temp_dir().join(format!("space-hunter-key-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = |name: &str| folder.join(name).to_string_lossy().into_owned();
        let (key, file) = (path("key"), path("update.txt"));
        let make = [
            "-q", "-t", "ecdsa", "-b", "256", "-N", "", "-C", "", "-f", &key,
        ];
        run(Command::new("ssh-keygen").args(make)).unwrap();
        let notice = Notice {
            version: Version::parse("1.2.3").unwrap(),
            date: "2027-01-15".into(),
            files: vec![Offered {
                machine: Machine::X64,
                size: 5,
                sha256: [9; 32],
            }],
            notes: "New:\n\n- \u{fc}".into(),
        };
        let text = notice.text().unwrap();
        std::fs::write(&file, &text).unwrap();
        run(Command::new("ssh-keygen").args(["-Y", "sign", "-f", &key, "-n", NAMESPACE, &file]))
            .unwrap();
        let signature = std::fs::read_to_string(format!("{file}.sig")).unwrap();
        let public = std::fs::read_to_string(format!("{key}.pub")).unwrap();
        std::fs::remove_dir_all(&folder).unwrap();
        let signed = text + &signature.replace("\r\n", "\n");
        assert_eq!(read(signed.as_bytes(), &[public.trim()]), Ok(notice));
    }
}
