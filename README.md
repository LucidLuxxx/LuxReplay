# LuxReplay

A tiny instant-replay recorder for Windows, in the spirit of OBS's *Replay Buffer* but with almost
nothing else: it keeps the last few minutes of your screen and audio in RAM, and when you press a
hotkey it saves that footage to an MP4. Nothing is written to disk until you press the key.

- **Light on your game.** Screen capture, scaling and H.264 encoding all happen on the GPU's hardware
  encoder (NVENC / AMF / Quick Sync). Only the *compressed* video is kept in RAM, and saving just
  copies it into an MP4 with no re-encoding.
- **Small.** A single `LuxReplay.exe`, no installer, no background services. It sits in the system tray.
- **HDR friendly.** If your monitor is in HDR mode, clips are converted to SDR on the GPU so they don't
  look washed out (same idea as OBS's "Force SDR").
- **One audio track.** Game/desktop sound and your microphone are mixed into a single track, with a
  separate level slider for the mic so you can fix quiet clips without changing your Windows mic volume.

![Settings window](docs/settings.png)

## Download and run

On the [Releases](../../releases) page there are two downloads. Pick one:

- **`LuxReplay-Setup-x.y.z.exe`, the installer (recommended).** Installs for your user account, with no
  administrator prompt, adds a Start menu entry and an uninstaller in *Settings > Apps*. Updating is
  just running a newer installer.
- **`LuxReplay-Portable.zip`, the portable version.** No installation: unzip it into a folder of its own (for
  example `C:\Tools\LuxReplay\`) and double-click `LuxReplay.exe`. Delete the folder to remove it.

Then:

1. Start LuxReplay. It begins recording straight away.
2. Find its icon in the system tray (click the `^` next to
   the clock) and right-click it for the menu. Double-click the icon to open Settings.
3. Press **Ctrl+Shift+F10** (the default hotkey) to save the last minute (the default length).
   Clips go to `Videos\LuxReplay`.

**Windows SmartScreen:** the installer and the exe aren't code-signed, so Windows may show "Windows protected your PC".
Click **More info** then **Run anyway**. Some antivirus programs may also be suspicious of any program
that records the screen and registers a hotkey; the full source is in this repository if you want to
check it or build it yourself.

### Requirements
- Windows 10 (version 2004 or newer) or Windows 11, 64-bit. Windows 11 is recommended: on some Windows 10
  versions Windows draws a yellow border around the captured screen.
- A GPU with a hardware H.264 encoder and its current driver. It was developed and tested on an
  **NVIDIA** card. **AMD** and **Intel** GPUs use the same Windows APIs and should work, but they are
  untested, so please open an issue if yours doesn't (include the log, see *Troubleshooting*).
- On Windows "N" / "KN" editions, install Microsoft's *Media Feature Pack* (otherwise the video
  encoder is missing).

## Settings

Open Settings by double-clicking the tray icon (or right-click, then Settings). Press **Apply** to save.
Changes take effect within a couple of seconds; the recorder restarts its buffer when a change needs it.

| Setting | What it does |
|---|---|
| Replay length | How much footage a save keeps, 5 seconds to 5 minutes. Longer = more RAM. |
| Resolution | Output size of the clips. Default is **Native** (your monitor's resolution); lower options scale down on the GPU. Clips are never upscaled. |
| Quality | Bitrate preset: Low, Medium, High, Ultra. The window shows the estimated clip size and RAM use. |
| Frame rate | 30, 60 or 120 fps. Clips are constant frame rate (see below). |
| Monitor | One numbered button per connected monitor, in the same order as Windows' Display settings. Hover a number to see that monitor's name. |
| Save hotkey | Click the box, then press the key combination you want. |
| Pause hotkey | Optional. Pauses and resumes recording from the keyboard, even in a game (you hear a beep). Empty by default; click to set one, **Clear** to remove it. |
| Save folder | Where clips are written. |
| Audio | Record game/desktop sound, and optionally mix in your default microphone. |
| Mic level | Boosts or lowers the microphone **in clips only** (0 to 400 %, default 100 %). Discord and Windows are not affected. If clips sound too quiet, try 130-200 %. Loud peaks are softened instead of crackling. |
| Cursor | Show the mouse cursor in clips. |
| HDR | Convert HDR to SDR so clips look right (on by default; only does anything while the monitor is in HDR mode). |
| Startup | Start LuxReplay when you sign in or unlock your PC (creates a Task Scheduler task; unticking removes it). |
| Feedback | Beep when a clip is saved or when recording is paused / resumed. |

### Tray menu
Save now, Settings, Open clips folder, Pause recording, Exit. A paused recorder stays paused after you
exit and restart LuxReplay (or restart the PC) until you un-pause it from the same menu.

### Advanced options (`config.toml`)
Settings are stored in `%APPDATA%\LuxReplay\config.toml`. A few options have no checkbox. Edit the
file in Notepad; the recorder notices the change within a couple of seconds.
A value LuxReplay doesn't recognise (or a mistyped key) only resets that one setting to its default, and
the Settings window lists what it ignored; press Apply there to rewrite the file with valid values.

| Key | Default | Meaning |
|---|---|---|
| `cpu_priority` | `"below_normal"` | CPU priority of the recorder, so a CPU-bound game always wins. Set `"normal"` if you ever see dropped frames while your CPU is maxed out. |
| `gpu_priority` | `"high"` | GPU scheduling priority of the recorder's small GPU jobs. `"high"` keeps clips smooth even when a game maxes out the GPU. `"normal"` takes the least performance from a GPU-bound game (try it if a benchmark score drops while recording), but under a heavy GPU load the recorder may fall behind and repeat frames. Capture restarts automatically when you change it. |
| `hdr_paper_white_nits` | `0` | Brightness treated as SDR white when converting HDR clips. `0` = use Windows' "SDR content brightness" setting. Raise it (try 250-300) to darken HDR clips, lower it to brighten them. |
| `debug_log` | `false` | Write `%APPDATA%\LuxReplay\luxreplay.log`. Restart LuxReplay after changing it. Leave off normally; nothing is logged or formatted while it is off. |

## Good to know

- **Use borderless-windowed or windowed mode** for games. Exclusive fullscreen can capture a black screen.
- **Clip length:** saves start on a keyframe (one every 2 seconds), so a clip can be up to 2 seconds
  longer than the length you chose.
- **Frame rate:** clips are true constant frame rate. Windows only delivers a new frame when something on
  screen changes, so unchanged frames are repeated (very cheap for the encoder). If a game renders fewer
  frames than your setting (say 47 fps in a 60 fps recording), those repeats show up as judder, which is
  the game's own frame rate and not something the recorder can add to.
- **Speakers:** audio comes from your default playback device and default microphone. If you play through
  speakers, the mic will also pick up the game. Use headphones or untick the mic.
- **Sleep and HDR:** after waking from sleep, or when you toggle HDR (Win+Alt+B), the recorder restarts its
  capture automatically. The replay buffer starts empty again.
- **Start with Windows** runs at logon and at workstation unlock, so it also comes back after the PC wakes
  from sleep, if Windows asks for your password or PIN on wake. The task points at the exe's current
  location: if you move the exe, untick and re-tick the option (Apply each time).

## Troubleshooting

**No sound in clips.** The save notification says *"Clip saved WITHOUT sound"* when audio capture isn't
working. Make sure the sound is playing through your *default* playback device.

**"no microphone" notice.** Check Windows Settings > Privacy & security > Microphone > *Let desktop apps
access your microphone*.

**Nothing happens when I press the hotkey.** Another program may already use that combination. LuxReplay
tells you at startup; pick another one in Settings.

**Black video.** The game is in exclusive fullscreen. Switch it to borderless/windowed.

**Hotkey works but the clip is empty or very short.** Wait a few seconds after starting LuxReplay (or
after a restart of the capture) so the buffer has something in it.

**Anything else.** Set `debug_log = true` in `config.toml`, restart LuxReplay, reproduce the problem,
then look at `%APPDATA%\LuxReplay\luxreplay.log`. It records which encoder was chosen and what failed.
Attach it if you open an issue.

## Uninstall
**Installed with the installer:** *Settings > Apps > Installed apps > LuxReplay > Uninstall*. It stops
LuxReplay, removes the startup entry if you had one, and asks whether to delete your settings too.

**Portable:** untick **Start LuxReplay when I sign in or unlock my PC** in Settings and press Apply, choose **Exit** from
the tray menu, then delete `LuxReplay.exe` and the folder `%APPDATA%\LuxReplay`.

Your saved clips are never deleted.

## Build from source

You need [Rust](https://rustup.rs) and the Visual Studio Build Tools with the **Desktop development with C++**
workload (it includes the Windows SDK, which is used to embed the icon).

```
git clone https://github.com/LucidLuxxx/LuxReplay.git
cd LuxReplay
build.bat
```

`build.bat` runs `cargo build --release` and leaves the exe at `target\release\LuxReplay.exe`. Run the
tests with `cargo test`. To also build the installer, install [Inno Setup](https://jrsoftware.org/isdl.php) (6.3 or newer, 7 works too)
and run `installer\build-installer.bat`. The release build links the C runtime statically, so the exe runs on a clean
Windows install without the Visual C++ Redistributable.

### How it works

| Part | File | Notes |
|---|---|---|
| Screen capture | `src/capture.rs` | Windows Graphics Capture; frames stay on the GPU. The D3D11 video processor scales and converts to NV12; HDR is tone-mapped by a small pixel shader (`src/hdr.rs` holds the reference math). |
| Frame pacing | `src/pacer.rs` | Fixed-rate tick grid for constant-frame-rate output. |
| Video encode | `src/encoder.rs` | Hardware H.264 through a Media Foundation transform, fed GPU textures directly. |
| Audio | `src/audio.rs`, `src/mixer.rs` | WASAPI loopback + microphone, mixed on a clock into one 48 kHz stream, encoded as AAC. |
| Replay buffer | `src/ring.rs` | Rolling buffer of *encoded* packets (RAM is about bitrate x length). |
| Saving | `src/mux.rs`, `src/h264.rs` | Remuxes packets to MP4 without re-encoding. |
| Tray, hotkey | `src/app.rs`, `src/hotkey.rs` | Hidden window, tray icon, global hotkey. |
| Settings window | `src/settings.rs` | egui. It runs as a separate short-lived process (`LuxReplay.exe --settings`), so no UI code is loaded while you game. |
| Start with Windows | `src/startup.rs` | Task Scheduler task via `schtasks.exe`. |
| Config | `src/config.rs` | TOML file in `%APPDATA%\LuxReplay`. |

To change the icon, replace `assets/icon.ico` (multi-size, 16-256 px) and `assets/icon64.rgba` (64x64 raw
RGBA, used in the Settings window) and rebuild.

Publishing a new version: see [docs/RELEASING.md](docs/RELEASING.md).

## License

MIT. See [LICENSE](LICENSE).
