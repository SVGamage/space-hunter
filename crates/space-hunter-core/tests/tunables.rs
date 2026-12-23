//! Listing the Tunables of this machine, which must not change any.
#![cfg(windows)]

#[path = "../examples/common/mod.rs"]
mod common;

use std::process::Command;

use space_hunter_core::tunable::{TunableId, propose, read_facts};
use space_hunter_core::volume::list_volumes;

/// The settings Tunables change, as `reg.exe` prints them.
fn settings() -> Vec<String> {
    [
        (
            r"HKLM\SYSTEM\CurrentControlSet\Control\Session Manager\Memory Management",
            "PagingFiles",
        ),
        (
            r"HKLM\SYSTEM\CurrentControlSet\Control\Power",
            "HibernateEnabled",
        ),
        (
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\BitBucket\Volume",
            "MaxCapacity",
        ),
    ]
    .iter()
    .map(|(key, value)| {
        let out = Command::new("reg.exe")
            .args(["query", key, "/v", value, "/s"])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    })
    .collect()
}

#[test]
fn tunables_example_lists_without_admin() {
    let drive = std::env::var("SystemDrive").unwrap();
    let volume = list_volumes()
        .into_iter()
        .find(|v| v.root.starts_with(&drive))
        .unwrap();
    let before = settings();
    assert!(before[0].contains("PagingFiles"));
    let states = propose(&read_facts(&volume));
    for s in &states {
        println!("{}", common::tunable(s));
    }
    assert!(states.iter().any(|s| s.id == TunableId::Hibernation));
    assert!(states.iter().any(|s| s.id == TunableId::RecycleBinLimit));
    assert_eq!(settings(), before);
}
