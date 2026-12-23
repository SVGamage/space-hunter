//! Hibernation, through `powercfg.exe`.

use std::io;

use super::SetError;
use crate::tunable::HibernationMode;

/// The `powercfg` calls that lead from one mode to another.
fn powercfg_steps(from: HibernationMode, to: HibernationMode) -> Vec<Vec<String>> {
    use HibernationMode::{Full, Off, Reduced};
    let steps: Vec<Vec<&str>> = match (from, to) {
        (_, Off) => vec![vec!["off"]],
        // A custom size makes it a full file, so that goes first.
        (Off, Reduced) => vec![vec!["on"], vec!["/size", "0"], vec!["/type", "reduced"]],
        (Reduced | Full { .. }, Reduced) => vec![vec!["/size", "0"], vec!["/type", "reduced"]],
        (_, Full { .. }) => vec![vec!["on"], vec!["/type", "full"]],
    };
    let mut out: Vec<Vec<String>> = steps
        .into_iter()
        .map(|s| {
            let mut args = vec!["/hibernate".to_string()];
            args.extend(s.into_iter().map(String::from));
            args
        })
        .collect();
    if let Full { percent } = to {
        if percent != 0 {
            out.push(vec![
                "/hibernate".into(),
                "/size".into(),
                percent.to_string(),
            ]);
        }
    }
    out
}

/// Runs the steps with `powercfg`, and the ones back when one of them fails.
pub(super) fn set(
    from: HibernationMode,
    to: HibernationMode,
    powercfg: &dyn Fn(&[String]) -> io::Result<i32>,
) -> Result<(), SetError> {
    let run = |args: &[String]| match powercfg(args) {
        Ok(0) => Ok(()),
        Ok(code) => Err(format!("powercfg {} gave code {code}", args.join(" "))),
        Err(e) => Err(format!("powercfg: {e}")),
    };
    for (i, args) in powercfg_steps(from, to).iter().enumerate() {
        if let Err(message) = run(args) {
            let rolled_back = (i > 0).then(|| {
                // From here it may be in any mode: turn it all the way.
                let start = if from == HibernationMode::Reduced {
                    HibernationMode::Off
                } else {
                    to
                };
                powercfg_steps(start, from).iter().all(|a| run(a).is_ok())
            });
            return Err(SetError::Failed {
                message,
                rolled_back,
            });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;
    use HibernationMode::{Full, Off, Reduced};

    const FULL: HibernationMode = Full { percent: 0 };

    fn steps(from: HibernationMode, to: HibernationMode) -> Vec<String> {
        powercfg_steps(from, to)
            .iter()
            .map(|a| a.join(" "))
            .collect()
    }

    #[test]
    fn powercfg_steps_are_exact() {
        for from in [Off, Reduced, FULL] {
            assert_eq!(steps(from, Off), ["/hibernate off"]);
        }
        let reduce = ["/hibernate /size 0", "/hibernate /type reduced"];
        assert_eq!(steps(FULL, Reduced), reduce);
        assert_eq!(steps(Off, Reduced), ["/hibernate on", reduce[0], reduce[1]]);
        for from in [Off, Reduced] {
            let full = ["/hibernate on", "/hibernate /type full"];
            assert_eq!(steps(from, FULL), full);
            assert_eq!(
                steps(from, Full { percent: 75 }),
                [full[0], full[1], "/hibernate /size 75"]
            );
        }
    }

    /// Runs a change whose call number `fail` fails; what was called.
    fn run(from: HibernationMode, to: HibernationMode, fail: usize) -> (SetError, Vec<String>) {
        let calls = RefCell::new(Vec::new());
        let e = set(from, to, &|a| {
            calls.borrow_mut().push(a.join(" "));
            Ok(i32::from(calls.borrow().len() == fail + 1))
        })
        .unwrap_err();
        (e, calls.into_inner())
    }

    #[test]
    fn powercfg_failure_rolls_back() {
        let (e, calls) = run(Full { percent: 60 }, Reduced, 1);
        assert!(matches!(
            e,
            SetError::Failed {
                rolled_back: Some(true),
                ..
            }
        ));
        assert_eq!(
            calls[2..],
            [
                "/hibernate on",
                "/hibernate /type full",
                "/hibernate /size 60"
            ]
        );
        let (e, calls) = run(FULL, Reduced, 0);
        assert!(matches!(
            e,
            SetError::Failed {
                rolled_back: None,
                ..
            }
        ));
        assert_eq!(calls.len(), 1);
        let (_, calls) = run(Off, Reduced, 2);
        assert_eq!(calls[3..], ["/hibernate off"]);
    }
}
