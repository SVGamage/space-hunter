# Changelog

What changed for people who use Space Hunter. The notes of each release are taken from here.

## 0.1.0 (2026-12-24)

The first release, as a preview. **It deletes files, some of them for good, and few people have used it so far.** Have a backup of what matters to you.

- Shows where the space of a drive went: folders, a treemap, and kinds of file. With administrator rights it reads the file table of an NTFS drive directly, which is much faster.
- Cleans up temporary files, caches, old Windows versions, developer leftovers and what your own rules name. You see the whole plan before anything is deleted.
- Shrinks Windows' own space users, such as the hibernation file, the pagefile and System Restore. Most of these changes can be put back.
- Never connects to a network.

Good to know:

- The files are not signed yet, so Windows warns before the first start. The README says how to check them.
- This version was built while the repository was private, so it has no GitHub attestation. `SHA256SUMS` has the checksums.

Not checked before this release:

- **A real cleanup started from the app's window.** Automated tests delete real files on GitHub's test machines, but nobody has yet run a cleanup in the app on a PC in use.
- Changing a Windows setting from the app's window and putting it back. Automated tests did this for the Recycle Bin limit, the pagefile and the System Restore limit; not for the others.
- Windows 10, a screen reader, 150% and 200% scaling, and use by hand on an ARM64 PC.
- The code that restarts the app as administrator, builds the Cleanup Plan and runs it has been reviewed by nobody but its author.
