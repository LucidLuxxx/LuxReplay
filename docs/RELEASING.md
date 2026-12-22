# Publishing a release

1. **Bump the version** in `Cargo.toml` (`version = "x.y.z"`) and add an entry to `CHANGELOG.md`.
   The version is shown in the Settings window and in the exe's Properties > Details.
2. **Test:** `cargo test`
3. **Build both downloads:** run `installer\build-installer.bat` (needs
   [Inno Setup](https://jrsoftware.org/isdl.php) (6.3 or newer, 7 works too)). It builds the exe, then wraps it in the installer:
   - `target\release\LuxReplay.exe` (the portable version)
   - `dist\LuxReplay-Setup-x.y.z.exe` (the installer)

   Without the installer, `build.bat` alone gives you just the exe.
4. **Try both:** run the portable exe, save a clip and check it has picture and sound (VLC is the most
   forgiving player). Then run the installer, check the Start menu entry and the uninstaller in
   *Settings > Apps*. Quit any running copy of LuxReplay first.
5. **Checksums:** `build-installer.bat` prints the SHA-256 of both files at the end (or run
   `certutil -hashfile <file> SHA256` yourself). Paste them in the release notes.
6. **Tag and push:**
   ```
   git add -A
   git commit -m "Release vX.Y.Z"
   git tag vX.Y.Z
   git push origin main --tags
   ```
7. **Create the release** on GitHub: *Releases > Draft a new release*, choose the tag, drag
   **both** `dist\LuxReplay-Setup-x.y.z.exe` and `target\release\LuxReplay.exe` into the assets box,
   and paste the notes below.

Keep the `AppId` GUID in `installer\LuxReplay.iss` the same in every release: it is how Windows knows a
new installer is an upgrade of the old one.

## Release notes template

```
## LuxReplay vX.Y.Z

<what's new, 2-5 bullet points>

**Download `LuxReplay-Setup-X.Y.Z.exe` (installer, recommended) or `LuxReplay.exe` (portable, no install).**
LuxReplay lives in the system tray. Default hotkey: Ctrl+Shift+F10.

Windows SmartScreen may say "Windows protected your PC" because the files are not code-signed:
click *More info*, then *Run anyway*.

Needs Windows 10 (2004+) or 11 and a GPU with a hardware H.264 encoder (NVIDIA tested; AMD and Intel untested).

SHA-256 (installer): <paste>
SHA-256 (portable exe): <paste>
```
