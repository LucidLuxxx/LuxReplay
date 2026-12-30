# Publishing a release

1. **Bump the version** in `Cargo.toml` (`version = "x.y.z"`) and add an entry to `CHANGELOG.md`.
   The version is shown in the Settings window and in the exe's Properties > Details.
2. **Test:** `cargo test`
3. **Build both downloads:** run `installer\build-installer.bat` (needs
   [Inno Setup](https://jrsoftware.org/isdl.php) (6.3 or newer, 7 works too)). It builds the exe, then makes both downloads:
   - `dist\LuxReplay-Setup-x.y.z.exe` (the installer)
   - `dist\LuxReplay-Portable-x.y.z.zip` (the exe, the FFmpeg DLLs and the licences)

   Without the installer, `build.bat` alone gives you just the exe and its DLLs in `target\release`.
4. **Try both:** run the portable exe, save a clip and check it has picture and sound (VLC is the most
   forgiving player). Then run the installer, check the Start menu entry and the uninstaller in
   *Settings > Apps*. Quit any running copy of LuxReplay first.
5. **Checksums:** `build-installer.bat` prints the SHA-256 of both files at the end. Paste them in the release notes.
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
   **both** `dist\LuxReplay-Setup-x.y.z.exe` and `dist\LuxReplay-Portable-x.y.z.zip` into the assets box,
   give the release the title `LuxReplay vX.Y.Z`, and paste the notes below.

Keep the `AppId` GUID in `installer\LuxReplay.iss` the same in every release: it is how Windows knows a
new installer is an upgrade of the old one.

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

**SHA-256**
```
LuxReplay-Portable-X.Y.Z.zip       <paste hash>
LuxReplay-Setup-X.Y.Z.exe          <paste hash>
```
````
