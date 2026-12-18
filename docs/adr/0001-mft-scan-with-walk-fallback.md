# Read the NTFS MFT directly, fall back to a directory walk

A Scan reads the NTFS Master File Table directly when the app runs elevated on an NTFS Volume (seconds for a full system drive, WizTree-style), and falls back to a parallel directory walk otherwise (FAT/exFAT, network shares, not elevated). Both feed the same in-memory tree, so everything above the scanner is unaware of which one ran. The cost is two scanner implementations and an admin requirement for the fast path; we accept it because scan speed is the product's core promise.
