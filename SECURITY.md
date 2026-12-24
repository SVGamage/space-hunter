# Security

Space Hunter can run as administrator and deletes files, so mistakes in it matter. Thank you for reporting them.

**Please don't open a public issue for a security problem.** Report it on GitHub under [Security > Report a vulnerability](https://github.com/SVGamage/space-hunter/security/advisories/new). Only the maintainers can see it there.

Useful to know: the version (on the "Settings and About" page), your version of Windows, whether the app ran as administrator, and how to make it happen.

## What counts

- Deleting or changing something that wasn't in the Cleanup Plan, or that is a Protected Path.
- Another user or program getting more rights through Space Hunter: through links, DLLs next to the `.exe`, its settings file, or its arguments.
- Any network connection. The app is meant to make none ([ADR 0003](docs/adr/0003-no-network-access.md)).

## Which versions

Fixes go into the newest release. There are no updates for older ones, and the app doesn't look for new versions by itself.
