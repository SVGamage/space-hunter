# No network access, no telemetry

*Replaced by [ADR 0007](0007-connects-only-when-asked.md) from 0.7.0. Versions up to 0.6.0 make no connection at all.*

Space Hunter makes no network connections at all: no telemetry, crash reporting, update checks or online lookups. A tool that reads every file name on a drive while running elevated must be trivially auditable as offline. Releases are distributed through GitHub, and users update by hand.
