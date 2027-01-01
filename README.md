# LuxReplay

OBS's replay buffer as a small tray app for Windows. It keeps the last minutes of your screen in memory and saves them
when you press a hotkey. An overlay shows what the recording costs your game.

- **Recording by OBS.** It uses libobs, the library behind OBS Studio. You don't need OBS installed: on the first start
  the needed parts of OBS 32.1.0 are downloaded from the official release on GitHub and their checksum is verified.
- **All encoder settings.** The settings of every encoder (NVENC, AMF, Quick Sync, x264, AV1, and the audio encoders) come
  live from OBS, so what OBS lets you set for an encoder, you can set here.
- **Small.** The tray program itself needs a few MB. OBS runs in a process of its own, and the settings window takes
  no memory once it is closed.

## Use

| | Default |
|---|---|
| Save the replay | Ctrl+Shift+F10 |
| Pause or resume | Ctrl+Shift+F9 |
| Show or hide the overlay | Ctrl+Shift+F7 |

Settings apply as soon as you change them. Most of them start the recording anew, with an empty replay.

Click the tray icon for the settings, right-click it for the menu. Closing the window leaves LuxReplay in the tray.
"Start with Windows" and "Start minimized" are under General.

The installer puts LuxReplay into your user folder. Without it, keep LuxReplay in a folder it can write to (not in `Program Files`). Settings and logs are in `%APPDATA%\LuxReplay`.

OBS needs the [Microsoft Visual C++ Redistributable](https://aka.ms/vs/17/release/vc_redist.x64.exe). Most PCs have it
already.

## Overlay

Frame rate with 1% and 0.1% lows, GPU 3D (D3D) and encoder load, temperatures, power, VRAM, CPU, RAM, what LuxReplay
itself uses, the active encoder with its settings, and frames missing in the replay. The frame rate and the
loads are averages of the last 5 seconds in the game, the lows of the last 30; both can be changed. Time in other windows
doesn't count. After you change a recording setting the figures start anew, and the frame rate with the settings before is shown next to the new one.

It measures with [PresentMon](https://github.com/GameTechDev/PresentMon) and
[LibreHardwareMonitor](https://github.com/LibreHardwareMonitor/LibreHardwareMonitor), downloaded once under
Settings > Overlay.

- **Admin rights:** frame rates and the CPU's temperature need them, so Windows asks when the overlay is first shown. Only
  the measuring helper gets them. It keeps running for 10 minutes after you hide the overlay.
- **PawnIO:** CPU temperature and power also need the driver [PawnIO](https://pawnio.eu), which you install yourself.
- **Borderless or windowed fullscreen:** a game in exclusive fullscreen covers the overlay.
- The overlay isn't in your replays (Windows 10 2004 or later), and nothing is loaded into the game.
- In a game that runs in a window, switch the overlay on while that window is in front.

## Build

Rust with the MSVC toolchain on 64-bit Windows:

```
cargo build --release
```

For the installer, open `installer/LuxReplay.iss` in Inno Setup 7 and compile it.

The overlay's helper (`sensors/Sensors.cs`) is compiled along with it by the C# compiler that is part of Windows.

`cargo test` runs the unit tests. The live tests record your screen: put the test program and `LuxReplay.exe` into a folder
where LuxReplay has downloaded OBS, then run the test program there with `--ignored --nocapture live_tests`.

## License

GNU General Public License, version 3 only: see [LICENSE](LICENSE). LuxReplay isn't made or endorsed by the OBS project.

Downloaded at run time, under their own licenses: OBS Studio (GPL-2.0-or-later), PresentMon (MIT), LibreHardwareMonitor
(MPL-2.0).
