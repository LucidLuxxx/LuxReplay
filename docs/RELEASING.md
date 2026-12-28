# Publishing a release

1. **Bump the version** in `Cargo.toml` (`version = "x.y.z"`) and add an entry to `CHANGELOG.md`.
   The version is shown in the Settings window and in the exe's Properties > Details.
2. **Test:** `cargo test`
3. **Build both downloads:** run `installer\build-installer.bat` (needs
   [Inno Setup](https://jrsoftware.org/isdl.php) (6.3 or newer, 7 works too)). It builds the exe, then wraps it in the installer:
   - `target\release\LuxReplay.exe` (the plain exe, which becomes the portable version in step 7)
   - `dist\LuxReplay-Setup-x.y.z.exe` (the installer)

   Without the installer, `build.bat` alone gives you just the exe.
4. **Try both:** run the portable exe, save a clip and check it has picture and sound (VLC is the most
   forgiving player). Then run the installer, check the Start menu entry and the uninstaller in
   *Settings > Apps*. Quit any running copy of LuxReplay first.
5. **Portable zip and checksums:** put the exe in a versioned zip named `LuxReplay-Portable-x.y.z.zip` (for example
   `powershell Compress-Archive -Path target\release\LuxReplay.exe -DestinationPath dist\LuxReplay-Portable-x.y.z.zip -Force`).
   `build-installer.bat` prints the SHA-256 of the installer and the exe at the end; to hash the zip too run
   `certutil -hashfile dist\LuxReplay-Portable-x.y.z.zip SHA256`. Paste them in the release notes.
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

**Requirements:** Windows 10 (2004 or newer) or Windows 11, and a GPU with a hardware H.264 encoder
and a current driver. Developed and tested on NVIDIA; AMD and Intel are untested.

See the [README](https://github.com/LucidLuxxx/LuxReplay#readme) for settings and troubleshooting.

**SHA-256**
```
LuxReplay-Portable-X.Y.Z.zip       <paste hash>
LuxReplay-Setup-X.Y.Z.exe          <paste hash>
```
````
