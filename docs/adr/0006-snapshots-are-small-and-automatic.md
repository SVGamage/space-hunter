# Snapshots are small and saved automatically

People ask "what grew?" when a drive is full, and by then it is too late to start recording. So the app saves a Snapshot after every finished Scan of a drive in or at the PC, without being asked. `[snapshots] save = false` turns that off, and if the settings file can't be understood, nothing is saved.

A Snapshot holds every folder, and files from 1 MiB, not the whole Scan. On a drive with 1.6 million entries that is about 3.5 MB instead of 20 MB, and folder totals stay exact, so growth from many small files still shows at their folder. The price is that a large new file can't be told from one that was under 1 MiB before; the app says so. At most six are kept per Volume, spread over a year.

They are in `%LOCALAPPDATA%\SpaceHunter\Snapshots`, also for a portable copy of the app. Runs with and without administrator rights have to find the same ones, and `%APPDATA%` may be copied to other PCs. They list names of files, which is why they never leave the user's profile, and why the settings page can delete all of them.

What one of two Scans could not open is never called growth. Otherwise the first Scan as administrator would "find" gigabytes that were there all along.
