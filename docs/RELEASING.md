# Publishing a release

1. **Bump the version** in `Cargo.toml` (`version = "x.y.z"`) and add an entry to `CHANGELOG.md`.
   The version is shown in the Settings window and in the exe's Properties > Details.
2. **Test:** `cargo test`
3. **Build:** `cargo build --release`. Both downloads need these seven files from `target\release`: `LuxReplay.exe`,
   the four FFmpeg DLLs, `LICENSE.txt` and `FFmpeg-LICENSE.txt`:
   - `LuxReplay-Setup-x.y.z.exe`: open `installer\LuxReplay.iss` in [Inno Setup](https://jrsoftware.org/isdl.php) 7 and?
?     choose *Build > Compile*. It lands in `dist` and takes its version from the exe
   - `LuxReplay-Portable-x.y.z.zip`: the same files zipped
4. **Try both:** run the portable exe, save a clip and check it has picture and sound (VLC is the most
   forgiving player). Then run the installer, check the Start menu entry and the uninstaller in
   *Settings > Apps*. Quit any running copy of LuxReplay first.
5. **Checksums:** get the SHA-256 of both files with `Get-FileHash <file>` in PowerShell. Paste them in the release notes.
   The downloads contain GPL-licensed FFmpeg libraries: keep `FFmpeg-LICENSE.txt` in both, and make the matching
   FFmpeg source available with the release.
6. **Tag and push:**

   ```text
   git add -A
   git commit -m "Release vX.Y.Z"
   git tag vX.Y.Z
   git push origin main --tags
   ```

7. **Create the release** on GitHub: *Releases > Draft a new release*, choose the tag, drag
   **both** `LuxReplay-Setup-x.y.z.exe` and `LuxReplay-Portable-x.y.z.zip` into the assets box,
   give the release the title `LuxReplay vX.Y.Z`, and paste the notes below.

Keep `AppId={{F59DA68E-D89A-43E0-8770-613E07B3DE57}` in `installer\LuxReplay.iss` the same in every release: it is how
Windows knows a new installer is an upgrade of the old one.

## Release notes template

````markdown
## LuxReplay vX.Y.Z

**What's new**
- <user-facing change>
- <user-facing change>

**Downloads**
- `LuxReplay-Setup-X.Y.Z.exe` is the installer (recommended). It installs for your user account,
  adds a Start menu entry and uninstaller, and keeps settings when upgrading.
- `LuxReplay-Portable-X.Y.Z.zip` needs no installation: unzip it and run `LuxReplay.exe`.

LuxReplay lives in the system tray. Right-click its icon for the menu, or double-click it to open
Settings. Default hotkey: **Ctrl+Shift+F10**.

**Windows SmartScreen** may say "Windows protected your PC" because the files are not code-signed.
Click *More info*, then *Run anyway*.

**Requirements:** Windows 10 (2004 or newer) or Windows 11, ideally with a hardware video encoder
and a current driver. Developed and tested on NVIDIA; AMD and Intel are untested.

See the [README](https://github.com/LucidLuxxx/LuxReplay#readme) for settings and troubleshooting.

**License:** LuxReplay is free software under the GNU GPL, version 3 or later. The downloads include unmodified FFmpeg 9.1
libraries, also under the GPL ([FFmpeg source](https://github.com/FFmpeg/FFmpeg/tree/n9.1)).

**SHA-256**
```
LuxReplay-Portable-X.Y.Z.zip       <paste hash>
LuxReplay-Setup-X.Y.Z.exe          <paste hash>
```
````
