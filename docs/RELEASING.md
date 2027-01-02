# Publishing a release

1. **Bump the version** in `Cargo.toml` and add an entry to `CHANGELOG.md`.
   If the windows have changed, update `docs/manual.html` and its pictures, and make `docs/LuxReplay-Manual.pdf` from it (the
   command is at its top). The manual names the version, too.
2. **Test:** `cargo test`, and the live tests (see the README).
3. **Build:** `cargo build --release`, then make both downloads:
   - `LuxReplay-Setup-x.y.z.exe`: open `installer\LuxReplay.iss` in [Inno Setup](https://jrsoftware.org/isdl.php) 7 and
     choose *Build > Compile*. It lands in `dist` and takes its version from the exe.
   - `LuxReplay-Portable-x.y.z.zip`: `LuxReplay.exe`, `LICENSE` and the manual.
4. **Try both,** best on a PC that has never had LuxReplay: download OBS, save a replay, show the overlay, uninstall.
5. **Tag and push:** `git tag vx.y.z`, then `git push origin main vx.y.z`.
6. **Create the release** on GitHub from the tag, with both files, the entry of the changelog and their SHA-256
   (`Get-FileHash <file>`).

"Update automatically" finds a release by its tag and both files by their names, so these must look exactly as above. It gets
every release that isn't a draft or a pre-release as soon as it is published.

Keep `AppId` in `installer\LuxReplay.iss` the same in every release: it is how Windows knows that a new installer is an
upgrade of the old one.

Windows SmartScreen may warn because the files aren't signed: *More info*, then *Run anyway*.
