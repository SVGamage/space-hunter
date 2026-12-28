# Duplicates are compared before they go

Removing an extra copy is the first thing the app does with files that somebody made and that nothing can make again. A mistake here can cost someone their only copy, so what a search found earlier is not trusted.

Right before a copy goes, during the run, it is compared byte by byte with one that stays. Both are held open while that happens, so that no program can write to them, and the one that stays is held until the other is in the Recycle Bin. If the two differ, if the other one is gone, or if anything else in the Cleanup Plan covers it, the copy is left where it is. The price is that a run reads twice what it removes, which takes about as long as the search took for those files.

That is why the search doesn't need a cryptographic hash. It uses XXH3 with 128 bits, which was 15 times as fast as SHA-256 when we measured it. Two different files that somebody built to have the same hash would be listed together, and then refused in the run.

Copies go to the Recycle Bin and can't be set to be deleted for good, although other Review items can. Windows decides what really happens: a bin that fills up or is turned off meanwhile deletes instead, and the shell only takes a path, where another file may be by then. So the bin's room is read again before each copy, and the file that was compared is asked afterwards whether it is in the bin. If it isn't, no further copies go. On a drive without a Recycle Bin they can be looked at but not ticked. The price is that a large set of copies may not fit in the bin at once, and has to go in several runs.

The search reads what is in files, which the app never did before. It starts only when the user asks, keeps nothing after the window is closed, and writes neither contents nor hashes to the log.
