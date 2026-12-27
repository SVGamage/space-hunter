# The app connects only when asked

Replaces [ADR 0003](0003-no-network-access.md) from 0.7.0.

Updating by hand means that most people keep an old version, and with a tool that deletes files an old version can be a dangerous one. So the app can now look for a newer version, download it and put it in its own place. It does so only when the user presses "Check for updates" or "Download", and only from GitHub. Nothing is checked at start or in the background. There is still no telemetry, no crash reporting and no online lookup of anything found on a drive.

As administrator the app never connects. The code that handles data from the internet then never has the rights to change Windows, and the promise that mattered most in ADR 0003 stays: a process that reads every file name on a drive with administrator rights is offline. The price is that the app can't update itself in `C:\Program Files`.

An update is accepted only with a signature by a key that the owner keeps off GitHub. A checksum next to the file would be changed by whoever changes the file. The price is a step by hand in each release, and that everyone has to update by hand once if both keys are lost.

This has to stay easy to check. One source file connects, with Windows' own WinHTTP and no network crate. `winhttp.dll` is not loaded until the first click, and `cargo xtask audit` refuses every other way to connect.
