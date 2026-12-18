# Relaunch the whole app elevated rather than use an elevated helper

The app starts non-elevated and, when an MFT Scan or a Tunable needs admin rights, relaunches itself elevated as a single process. We accept losing drag-and-drop from Explorer while elevated (UIPI blocks it) in exchange for one binary and no IPC. The upgrade path, if that loss starts to matter, is a non-elevated UI talking over a named pipe to a small elevated broker.
