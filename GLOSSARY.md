# Space Hunter

A Windows desktop tool that shows where a drive's space has gone and what can be done to get it back.

## Language

### Measuring space

**Volume**:
A mounted drive (e.g. `C:`) whose space is being examined.
_Avoid_: Disk, partition, drive (when the mounted filesystem is meant)

**Scan**:
One complete pass over a Volume that records every file and folder with its sizes.
_Avoid_: Index, crawl, analysis

**Allocated Size**:
The space a file actually occupies on the Volume after compression, sparseness and cluster rounding; a hard-linked file contributes its Allocated Size once, no matter how many paths point to it. The headline number everywhere.
_Avoid_: Size on disk, real size, physical size

**Logical Size**:
The length of a file's contents as applications see it, regardless of how it is stored.
_Avoid_: Apparent size, file size

**Overview**:
The first page of a scanned Volume: what takes the most space, what grew, and what can be freed.
_Avoid_: Dashboard, home, summary

**Map**:
The picture of the folder on screen in Files: each part is as large as its Allocated Size, in the colour of its Main Kind. What is too small to draw is one part, "smaller items", so no space is left out.
_Avoid_: Treemap (except in code), chart

**Main Kind**:
The kind of file, such as Video, that takes up the most of a folder.
_Avoid_: File type, dominant type

**Find**:
Looking in a finished Scan for files and folders by name, size, age or kind; nothing on the Volume is read again.
_Avoid_: Filter, query

**Empty Folder**:
A folder with nothing in it but Empty Folders, as far as the Scan could look.
_Avoid_: Unused folder

**Export**:
A file with the rows of a view, as CSV or HTML, that the user saves where they like. It isn't kept or read again by the app.
_Avoid_: Report, dump, Snapshot

**Duplicates**:
Files on one Volume with the same contents, stored more than once. Several paths of one hard-linked file are not Duplicates.
_Avoid_: Clones, twins, similar files

**Copy**:
One of the files of a group of Duplicates. All of them are copies, also the one that stays.
_Avoid_: Original

### Getting space back

**Cleanup Action**:
Anything the user can do through the app that frees space on a Volume.
_Avoid_: Fix, optimization, clean

**Cleanup Plan**:
A reviewed basket of Cleanup Actions that the user runs as one batch; nothing destructive happens outside a Cleanup Plan.
_Avoid_: Cart, queue, selection, job

**Category**:
A named, recognisable kind of Removable or Tunable space (e.g. "Chrome cache", "Windows Update download cache") with a fixed Risk Level.
_Avoid_: Cleaner, rule (for built-ins), group

**Marker**:
A file or folder that proves that a folder is what a Category takes it for, such as `pom.xml` beside `target`.
_Avoid_: Signature, fingerprint

**Removable**:
A kind of Cleanup Action where deleting the items gives the space back, and nothing the user cares about is lost (temp files, caches, Recycle Bin contents).
_Avoid_: Junk, garbage, deletable

**Tunable**:
A kind of Cleanup Action that shrinks space Windows reserves by changing a system setting (pagefile size, hibernation file, System Restore quota, Reserved Storage).
_Avoid_: Configurable, setting, optimization

**Custom Rule**:
A user-defined pattern that marks matching paths as Removable with a chosen Risk Level.
_Avoid_: Filter, user category, custom cleanup

**Risk Level**:
How much a Cleanup Action could hurt: **Safe** (regenerated automatically), **Review** (user data, check first) or **Expert** (a system trade-off).
_Avoid_: Severity, danger, safety rating

**Protected Path**:
A location no Cleanup Action, not even one from a Custom Rule, may ever touch.
_Avoid_: Blacklist, excluded folder, system folder

### Over time

**Snapshot**:
The folders and large files of a Scan with their sizes, saved so that a later Scan can be compared with it.
_Avoid_: Cache, history, saved scan

**Comparison**:
What grew, shrank, is new or is gone in a Scan since a Snapshot of the same Volume. What only one of the two could look into is left out, and named as "not compared".
_Avoid_: Diff, delta, report

**Pace**:
How fast a Volume filled up since a Snapshot, told as when it would be full if that goes on. It is left out where it would promise too much, for example if the Snapshot is younger than two weeks.
_Avoid_: Forecast, prediction, trend

**Unaccounted Space**:
The part of a Volume's used space that no file in the Scan explains. It consists of parts, such as the file table, folder indexes, or space kept free for Windows updates, and of what is "Not explained". Restore points are a part only where the Scan did not see their files.
_Avoid_: Hidden space, missing space, other

### The app itself

**Update**:
Replacing the app with a newer version of itself, after the user asked for it. Updates of Windows are always called "Windows updates".
_Avoid_: Upgrade, patch
