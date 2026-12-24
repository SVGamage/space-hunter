# Changelog

What changed for people who use Space Hunter. The notes of each release are taken from here.

## 0.1.0 (not released yet)

The first release, as a preview. **It deletes files, some of them for good, and few people have used it so far.** Have a backup of what matters to you.

- Shows where the space of a drive went: folders, a treemap, and kinds of file. With administrator rights it reads the file table of an NTFS drive directly, which is much faster.
- Cleans up temporary files, caches, old Windows versions, developer leftovers and what your own rules name. You see the whole plan before anything is deleted.
- Shrinks Windows' own space users, such as the hibernation file, the pagefile and System Restore. Most of these changes can be put back.
- Never connects to a network.

Good to know:

- The files are not signed yet, so Windows warns before the first start. The README says how to check them.
- Not tested with a screen reader, at 150% or 200% scaling, or by hand on an ARM64 PC.
