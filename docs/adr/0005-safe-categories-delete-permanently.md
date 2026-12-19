# Safe Categories are deleted permanently; everything else is recycled

Moving a cache to the Recycle Bin frees no space until the bin is emptied, is very slow for hundreds of thousands of small files, and silently becomes a permanent delete above the bin's quota. So Cleanup Actions from Safe Categories delete permanently (the contents regenerate by definition), while Review and Expert items and anything the user picks by hand go to the Recycle Bin. The Cleanup Plan reports "freed now" and "freed after emptying Recycle Bin" separately. Locked files are skipped and reported; v1 never kills processes or schedules deletes for reboot.

**Amendment (2026-12-19, R18):** `Windows.old` is the one Review Category that is deleted permanently. It is owned by TrustedInstaller and larger than any Recycle Bin quota, so it cannot be recycled; the Cleanup Plan marks it "deleted permanently" and it runs only after the user confirms.
