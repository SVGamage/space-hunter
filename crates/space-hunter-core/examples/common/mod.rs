//! What the examples share.
#![allow(dead_code)]

use space_hunter_core::tunable::{Reversible, TunableState, TunableValue};
pub use space_hunter_core::view::format::size as human;

/// Asks on stdin; only `yes` is a yes.
pub fn confirmed(what: &str) -> Result<bool, String> {
    use std::io::BufRead;
    println!("Type yes to {what}:");
    let mut answer = String::new();
    std::io::stdin()
        .lock()
        .read_line(&mut answer)
        .map_err(|e| e.to_string())?;
    Ok(answer.trim() == "yes")
}

pub fn value(v: &TunableValue) -> String {
    match v {
        TunableValue::MaxBytes(Some(n)) => format!("at most {}", human(*n)),
        TunableValue::FileSize(0) => "as small as it gets".into(),
        TunableValue::FileSize(n) => human(*n),
        v => v.to_string(),
    }
}

/// One Tunable and its choices, for `tunables --list`.
pub fn tunable(s: &TunableState) -> String {
    let mut out = format!("{} [{}]\n    {}\n", s.name, s.id, s.description);
    if let Some(v) = &s.current {
        out += &format!("    now: {}", value(v));
        // A disk's value is its size.
        if let (Some(b), false) = (s.current_bytes, matches!(v, TunableValue::FileSize(_))) {
            out += &format!(", takes up {}", human(b));
        }
        out += "\n";
    }
    if let Some(b) = &s.blocked {
        out += &format!("    cannot be changed: {b}\n");
    } else if s.choices.is_empty() {
        out += "    nothing to gain\n";
    }
    for (i, c) in s.choices.iter().enumerate() {
        out += &format!(
            "    {i}: {}, frees {}{}{}\n",
            value(&c.value),
            c.gain.map_or("an unknown amount".into(), human),
            if c.restart { " after a restart" } else { "" },
            if s.recommended == Some(i) {
                " (recommended)"
            } else {
                ""
            },
        );
        for l in &c.loses {
            out += &format!("         {l}\n");
        }
    }
    if !s.choices.is_empty() {
        if s.elevated {
            out += "    needs administrator rights\n";
        }
        if s.reversible == Reversible::SettingOnly {
            out += "    the setting can be reverted, but not what was deleted\n";
        }
    }
    out
}
