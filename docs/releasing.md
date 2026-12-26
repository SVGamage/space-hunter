# Making a release

GitHub builds the files; nobody publishes a file from their own PC (R48). Replace `0.1.0` with the new version.

## 1. Checks by hand

What tests can't show. Use a PC whose contents are backed up or matter to nobody, and the newest `main`.

- [ ] A real cleanup with "Select all Safe": the report agrees with the plan, and the space really is free.
- [ ] One Windows setting changed and put back, for example the Recycle Bin limit.
- [ ] Windows 10 1809: the app starts, scans, and lists the Windows settings.
- [ ] As administrator: the Windows settings are listed, System Restore and Reserved Storage among them.
- [ ] *What grew*, with at least a day between two Scans, names what really grew. Compare two folders with Explorer. Once also as administrator against a Snapshot made without.

Wanted, and named in the changelog if missing: Narrator, 150% and 200% scaling, a real ARM64 PC.

**Only once** (0.1.0 went out without these):

- [ ] Someone other than the author has reviewed Tasks 4, 7 and 12 of [Plan 4](superpowers/plans/2026-12-23-app.md).
- [ ] Each Windows setting changed and put back once: hibernation, pagefile (with restarts), System Restore, Reserved Storage, Recycle Bin limit, a WSL disk. What is missing is named in the changelog.
- [x] The repository is public (2026-12-26). Before that: search the history for personal data and keys, and read the issues and pull requests, which become public too.
- [x] GitHub settings: `main` can't be deleted or force-pushed, and changes only through a pull request with the three CI jobs passed (2026-12-26).
- [ ] GitHub settings: private vulnerability reporting on, immutable releases on, tags `v*` protected.

## 2. Prepare

1. Set `version` in `Cargo.toml` and run `cargo check`, which updates `Cargo.lock`.
2. Give the version's section in `CHANGELOG.md` its date.
3. Merge to `main`, and wait until CI is green.
4. Rehearse if the workflow or `xtask` changed: on GitHub, Actions > Release > Run workflow. It builds everything and publishes nothing.

## 3. Tag

```
git switch main
git pull
git tag -a v0.1.0 -m "Space Hunter 0.1.0"
git push origin v0.1.0
```

The workflow stops if the tag and `Cargo.toml` differ, if the commit isn't on `main`, or if CI hasn't passed for it. Otherwise it makes a draft under Releases.

## 4. Try the draft

- [ ] Download both files and `SHA256SUMS` with a browser, so that Windows treats them as downloaded.
- [ ] `sha256sum --check SHA256SUMS`, and `gh attestation verify space-hunter-x64.exe --repo SVGamage/space-hunter`.
- [ ] Start it on a PC other than the one it was written on, then use "Restart as administrator".
- [ ] The notes are right. Only versions with a suffix, such as `0.3.0-rc.1`, are marked as a pre-release.

## 5. Publish

Press "Publish release". A published file is never replaced: a mistake gets a new version.
