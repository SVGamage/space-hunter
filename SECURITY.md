# Security

Space Hunter can run as administrator and deletes files, so mistakes in it matter. Thank you for reporting them.

**Please don't open a public issue for a security problem.** Report it on GitHub under [Security > Report a vulnerability](https://github.com/SVGamage/space-hunter/security/advisories/new). Only the maintainers can see it there.

Useful to know: the version (on the "Settings and About" page), your version of Windows, whether the app ran as administrator, and how to make it happen.

## What counts

- Deleting or changing something that wasn't in the Cleanup Plan, or that is a Protected Path.
- Another user or program getting more rights through Space Hunter: through links, DLLs next to the `.exe`, its settings file, or its arguments.
- An update that is installed although it isn't signed with the maintainer's key, or that is older than the version it replaces. Also if Space Hunter told you that a download is not from its makers: say when it was, and which version you have.
- Any connection to the internet other than the two you ask for, "Check for updates" and "Download". Those go only to `github.com` and to `githubusercontent.com`, where GitHub keeps the files, through the proxy set in Windows if there is one. As administrator there must be none at all ([ADR 0007](docs/adr/0007-connects-only-when-asked.md)). Versions up to 0.6.0 are meant to make no connection.

## Which versions

Fixes go into the newest release. Older ones get none. The app doesn't look for new versions by itself: press "Check for updates" in "Settings and About". Versions up to 0.6.0 have to be replaced by hand.
