# Making a release

GitHub builds the files; nobody publishes a file from their own PC (R48). Replace `0.1.0` with the new version.

## 1. Checks by hand

What tests can't show. Use a PC whose contents are backed up or matter to nobody, and the newest `main`.

- [ ] A real cleanup with "Select all Safe": the report agrees with the plan, and the space really is free.
- [ ] One Windows setting changed and put back, for example the Recycle Bin limit.
- [ ] Windows 10 1809: the app starts, scans, and lists the Windows settings.
- [ ] As administrator: the Windows settings are listed, System Restore and Reserved Storage among them.
- [ ] *What grew*, with at least a day between two Scans, names what really grew. Compare two folders with Explorer. Once also as administrator against a Snapshot made without.
- [ ] *Duplicates*, with files made for it: a search and a cleanup on an SSD and on a hard disk, one copy put back from the Recycle Bin, and a search on a USB drive. Pull the USB drive out during a search.
- [ ] A OneDrive folder with files that are only online: after a search of the whole drive, and of the folder above it, their status icons are the same as before.

Wanted, and named in the changelog if missing: Narrator, 150% and 200% scaling, a real ARM64 PC.

**Only once** (0.1.0 went out without these):

- [ ] Someone other than the author has reviewed Tasks 4, 7 and 12 of [Plan 4](superpowers/plans/2026-12-23-app.md).
- [ ] Each Windows setting changed and put back once: hibernation, pagefile (with restarts), System Restore, Reserved Storage, Recycle Bin limit, a WSL disk. What is missing is named in the changelog.
- [x] The repository is public (2026-12-26). Before that: search the history for personal data and keys, and read the issues and pull requests, which become public too.
- [x] GitHub settings: `main` can't be deleted or force-pushed, and changes only through a pull request with the three CI jobs passed (2026-12-26).
- [x] The two keys for updates exist, and their public halves are in `crates/space-hunter-core/src/update/keys.rs` (2026-12-27). A tagged build fails without them. How to make them is in Task 1, Step 2 of the [plan](superpowers/plans/2026-12-26-updates.md).
- [ ] GitHub settings: private vulnerability reporting on, immutable releases on, tags `v*` protected.

## 2. Prepare

1. Set `version` in `Cargo.toml` and run `cargo check`, which updates `Cargo.lock`.
2. Give the version's section in `CHANGELOG.md` its date.
3. Merge to `main`, and wait until CI is green.
4. Rehearse if the workflow or `xtask` changed: on GitHub, Actions > Release > Run workflow. It builds everything and publishes nothing.

## 3. Tag

**What is new.** Look at it before anything from the new `main` runs on this PC, because whoever gets into the account on GitHub can also change the program that signs:

```
git fetch origin main
git log --date=short --format="%h %ad %an, by %cn: %s" refs/space-hunter/signed..origin/main
git diff --stat refs/space-hunter/signed origin/main
```

- [ ] You know every commit and every file. If not, stop here.

`refs/space-hunter/signed` is the commit of the last release that was signed. `cargo xtask sign` sets it, and only on the PC where it runs, so nobody can move it on GitHub. On a new PC, or the first time, set it to a commit that you know from somewhere other than GitHub: `git update-ref refs/space-hunter/signed <commit>`.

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

## 5. Sign

Without this step nobody can update to the release from the app. It needs the owner's key, which is on no server and in no repository (R155).

```
git switch --detach v0.1.0
cargo xtask sign v0.1.0 --key <the private key>
```

It needs a folder without changes, at the commit that was tagged. It names every commit since the last signed release and asks whether you know them. Then it downloads the draft, checks that GitHub built both files on its own machines, from this tag and from the commit in this folder, shows what will be signed, and asks again. `ssh-keygen` then asks for the password of the key. At the end the draft has a file `update.txt`, and "Not signed yet" is gone from its notes.

**The keys.** Two are in `crates/space-hunter-core/src/update/keys.rs`, and the app accepts both. One is for every release, the spare is kept somewhere else.

- One is lost: sign the next version with the other, and replace the lost one in `keys.rs` in that same version.
- One may have been seen by someone else: the same, at once. Versions already out still accept it, so say in the notes that people should update.
- Both are lost: make two new ones. Everyone has to update by hand once.

## 6. Publish

Not while the notes say "Not signed yet". Press "Publish release". A published file is never replaced: a mistake gets a new version. From now on the app offers it to everyone who asks, unless it is a pre-release.
