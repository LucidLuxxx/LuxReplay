# LuxReplay

A tiny instant-replay recorder for Windows, in the spirit of OBS's *Replay Buffer* but with almost
nothing else: it keeps the last few minutes of your screen and audio in RAM, and when you press a
hotkey it saves that footage to a video file. Nothing is written to disk until you press the key.

- **Light on your game.** Screen capture and scaling happen on the GPU, and by default so does encoding
  (NVIDIA NVENC, AMD AMF or Intel Quick Sync). Encoded video and audio stay in RAM until you save; saving
  copies them into a file with no re-encoding.
- **OBS's recording settings.** Choose the format, video and audio encoder, rate control, preset, tuning,
  profile, B-frames and more, or leave the defaults alone.
- **Knows your PC.** Settings only offers encoders that really start on your hardware, and the frame rates and
  resolutions your monitor can show. The window follows the Windows light/dark theme.
- **Optimizes itself.** One click plays a short mini game, records it with different settings, and finds the best
  quality your PC can record without slowing games down.
- **Self-contained.** No background services. It sits in the system tray and is available as either an
  installer or a portable download.
- **HDR friendly.** If your monitor is in HDR mode, clips are converted to SDR on the GPU so they don't
  look washed out (same idea as OBS's "Force SDR").
- **Your microphone, your way.** Mix it into the game/desktop sound, or save it as a separate audio track for editing. It
  has its own level slider, so you can fix quiet clips without changing your Windows mic volume.

![Settings window](docs/settings.png)

## Download and run

On the [Releases](../../releases) page there are two downloads. Pick one:

- **`LuxReplay-Setup-x.y.z.exe`, the installer (recommended).** Installs for your user account, with no
  administrator prompt, adds a Start menu entry and an uninstaller in *Settings > Apps*. Updating is
  just running a newer installer.
- **`LuxReplay-Portable-x.y.z.zip`, the portable version.** No installation: unzip it into a folder of its own (for
  example `C:\Tools\LuxReplay\`) and double-click `LuxReplay.exe`. Keep the DLL files next to it. Delete the folder to remove it.

Then:

1. Start LuxReplay. It begins recording straight away.
2. Find its icon in the system tray (click the `^` next to
   the clock) and right-click it for the menu. Double-click the icon to open Settings.
3. Press **Ctrl+Shift+F10** (the default hotkey) to save the last minute (the default length).
   Clips go to the `LuxReplay-Clips` folder in your Videos folder.
4. To have your voice in clips, tick the microphone under Settings > Audio. It is off by default.

**Windows SmartScreen:** the installer and the exe aren't code-signed, so Windows may show "Windows protected your PC".
Click **More info** then **Run anyway**. Some antivirus programs may also be suspicious of any program
that records the screen and registers a hotkey; the full source is in this repository if you want to
check it or build it yourself.

### Requirements

- Windows 10 (version 2004 or newer) or Windows 11, 64-bit. Windows 11 is recommended: on some Windows 10
  versions Windows draws a yellow border around the captured screen.
- A graphics card with a hardware encoder and a current driver is recommended. It was developed and tested on an
  **NVIDIA** card. **AMD** and **Intel** encoders are supported but have not been tested on real hardware, so
  please open an issue if yours doesn't work (include the log, see *Troubleshooting*). Without a hardware
  encoder LuxReplay uses the processor (x264), which costs noticeably more CPU.

## Settings

Open Settings by double-clicking the tray icon (or right-click, then Settings). Press **Apply** to save.
Changes take effect within a couple of seconds; the recorder restarts its buffer when a change needs it.

| Setting | What it does |
| --- | --- |
| Replay length | How much footage a save keeps, 5 seconds to 5 minutes. Longer = more RAM. |
| Resolution | Output size of the clips. Default is **Native** (your monitor's resolution); lower options scale down on the GPU. Clips are never upscaled. |
| Recording format | Hybrid MP4 (default), Hybrid MOV, MKV, MP4, MOV, fragmented MP4/MOV, FLV, MPEG-TS or HLS. Only the encoders a format can hold are offered. |
| Video encoder | The encoders that work on this PC: NVIDIA, AMD or Intel hardware encoders, and x264, SVT-AV1 and AOM AV1 on the processor. |
| Encoder settings | Rate control, bitrate or quality, keyframe interval, preset, tuning, multipass, profile, look-ahead, adaptive quantization, B-frames and custom options. The list changes with the encoder. |
| Audio encoder, bitrate | AAC (default), Opus, FLAC, ALAC or PCM; 64 to 320 Kbps for AAC and Opus. The others are lossless. |
| Memory limit | The most RAM the replay may use. **Automatic** (default) works it out from your other settings, up to a quarter of the PC's memory. Untick it to choose a limit yourself. When the limit is reached, the oldest footage goes first. |
| File name prefix | What saved clips' names start with. |
| Frame rate | 30, 60 or 120 fps, as far as your monitor goes. Clips are constant frame rate (see below). |
| Monitor | One numbered button per connected monitor, in the same order as Windows' Display settings. Hover a number to see that monitor's name. |
| Save hotkey | Click the box, then press the key combination you want. |
| Pause hotkey | Optional. Pauses and resumes recording from the keyboard, even in a game (you hear a beep). **Ctrl+Shift+F9** by default; click to change it, **Clear** to remove it. |
| Debugging hotkey | Optional. **Start / stop logging** (**Ctrl+Shift+F8** by default) logs what LuxReplay does while you play, in a debug terminal that opens minimized. See [below](#debug-terminal). |
| Save folder | Where clips are written, `LuxReplay-Clips` in your Videos folder by default. Type a path or press **Browse...** to pick a folder. |
| Audio | Record game/desktop sound, and optionally your default microphone (off by default). |
| Mic track | **Mixed with desktop sound** (default): one track, heard in every player. **Separate audio track**: desktop sound is track 1 and your microphone track 2, so you can adjust or mute your voice in a video editor. Most players, websites and chat apps only play track 1. Not available for FLV. |
| Mic level | Boosts or lowers the microphone **in clips only** (0 to 400 %, default 100 %). Discord and Windows are not affected. If clips sound too quiet, try 130-200 %. Loud peaks are softened instead of crackling. |
| Cursor | Show the mouse cursor in clips (on by default; games that hide it stay without one). |
| HDR | Convert HDR to SDR so clips look right (on by default; only does anything while the monitor is in HDR mode). |
| Startup | Start LuxReplay when you sign in or unlock your PC (creates a Task Scheduler task; unticking removes it). |
| CPU priority | Normal by default. Choose Idle or Below normal to favor other apps, or Above normal or High to favor the recorder under CPU-heavy load. Applied within a couple of seconds. |
| GPU priority | Normal by default. Lower levels favor a GPU-heavy game; higher levels favor recording when the GPU is busy. Capture restarts automatically when you change it. |
| Feedback | Beep when a clip is saved, when recording is paused / resumed, and when the hotkey starts / stops logging. |
| Tips | When you change a setting, a pop-up explains it and offers suggestions that go well with it. On by default. |

**Defaults** resets only the settings on the page you are looking at. Nothing is saved until you press **Apply**.

### Optimize for this PC

**Settings > Optimize** (or the tray menu) finds the best recording settings by trying them out. Answer a few questions (what
matters most, highest frame rate, smooth or sharp, whether clips must play everywhere, and optionally how large a clip may get)
and press **Test my PC**. A mini game then plays by itself in full screen for about three to six minutes while LuxReplay records
it with one group of settings after the other. **Esc** cancels. Close your games first; the picture moves fast and flashes.

It measures the game's average and slowest frame rate with and without recording, lost and repeated frames in the clip, and how
busy the graphics card's encoder and the processor are. What costs most is decided first:

1. The game alone, and the smallest possible recording. Capturing the screen costs a little whatever the settings, and that part
   isn't held against better ones.
2. Frame rate and resolution, from the best your monitor can show downwards until your PC has headroom. Before 120 fps
   are chosen, the game is slowed down to about 130 fps and recorded at 120 and at 60 fps. On some PCs Windows hands over only
   every second frame of a game, and then a 120 fps clip is mostly repeats. So 120 fps have to bring at least 1.5 times the
   new frames that 60 fps do, unless you answered **Best clips**.
3. The encoder's preset, multipass, adaptive quantization, B-frames, look-ahead and tuning, in combination: the best looking one
   that works. What clearly fails rules out everything heavier, so about eight tries are enough. Which of two working combinations
   looks better follows from rules of thumb; the test doesn't measure picture quality.
4. The other GPU priority (High, or Normal if you use High). It only changes if that clearly helps.
5. The quality level and maximum bitrate, from the measured bitrate, your size limit and the memory the replay may use.
6. The result once more, for longer. If it doesn't hold, it goes a step down. This time a 10-second clip is really saved to your
   clips folder, to check its size, length and sound, and deleted again. If it is above your size limit, the bitrate goes down.

The game alone is measured again before every recording, because a graphics card slows down a little as it warms up.

**Better settings often cost the game no extra fps.** The video encoder is a separate part of the graphics card, and most of the cost
is capturing the screen. Settings that are too high damage the clip instead: frames are lost or repeated. The result shows both.

CPU priority isn't tried, because with a graphics card encoder LuxReplay needs less than 1% of the processor.

Lossless is left out on purpose: such clips are often ten times larger or more, don't fit into memory and don't play in many programs.

You then see your settings next to the recommended ones, with the reasons. **Nothing changes until you press *Use these settings*,**
and only resolution, frame rate, video encoder settings and GPU priority ever do. Hotkeys, folders, sound, microphone, monitor, replay length
and everything else stay as they are.

Everything is logged from the first second. After each test, also a failed one, a report is saved in `LuxReplay-Reports` in your
Documents folder. Like the debug terminal's, it begins with instructions for an AI, so you can upload it to ChatGPT or Claude as
it is. It holds no video or sound, and your user folder's name is removed.

The game shows its frame rate in the corner. It draws as fast as it can and never waits for the monitor, so fixed refresh rates,
G-SYNC, FreeSync and V-Sync don't change the result. If a frame rate limiter is active, the test works around it and tells you.

The recorder pauses during the test and starts again by itself, with an empty replay buffer. The test also works while recording is
paused; it stays paused afterwards. A test scene can't stand for every
game: if one still runs worse than you like, choose *Smooth games* and test again.

### Debug terminal

**Settings > General > Open debug terminal** (or the tray menu) opens a terminal window that shows what LuxReplay is doing
and what it costs your PC:

- **Live figures**, once a second: frames encoded, repeated and lost, time per frame, bitrate, GPU encoder use, CPU, RAM and
  video memory, replay buffer, and sound and microphone levels.
- **Bars and graphs** of the same figures. In each bar, green is LuxReplay, orange is all other programs, and grey is free.
  The graphs show the last minute of frame rate and bitrate; seconds with lost frames are red. They keep running while you
  log, because the terminal draws them itself and that takes next to no time. In a small window you get plain figures
  instead: make it larger to see the charts.
- **Every change you apply** in Settings: what changed, whether it is really in force (as reported by the encoder and
  Windows), and after about 15 seconds how the figures moved compared with before.
- **Problems** such as lost frames, a full memory limit or a microphone that isn't delivering, and all log messages.

The terminal by itself is only a live view: nothing is written to a file until you start logging. If it is already open, the
button and the tray menu bring it to the front.

**While you play:** use the logging hotkey (change it under **Settings > Hotkeys**), and you never have to leave the game.

1. Press **Start / stop logging** (Ctrl+Shift+F8). If the terminal isn't open yet, it opens minimized, and logging starts right
   away. You hear a beep.
2. Press it again to stop. You hear a different beep. The terminal stays open and keeps the log. Pressing the hotkey once more
   continues the same log.
3. After the game, bring the terminal to the front (taskbar, tray menu or Settings) to see the results and decide whether to
   save them.

In the window itself, **S** starts and **Q** stops logging; these keys only work while that window is in front, never from inside
a game. While logging, everything goes into a file in your temp folder. When you stop, you can save it as a report in
`LuxReplay-Reports` in your Documents folder; otherwise it is deleted. If you close the window with an unsaved log, LuxReplay asks
first. You can upload the report to an AI of your choice, such as ChatGPT or Claude, for a summary and suggested settings: the
file begins with instructions for the AI. It holds your settings, hardware and measurements, but no video or sound, and the name
of your user folder is removed. LuxReplay never uploads anything itself.

LuxReplay only measures and reports while the terminal shows live figures or logs. The rest of the time, nothing of this runs.

### Tray menu

Save now, Settings, Optimize for this PC, Open clips folder, Debug terminal, Pause recording, Reset to default, Exit. A paused recorder stays paused after you
exit and restart LuxReplay (or restart the PC) until you un-pause it from the same menu.

**Reset to default...** asks first, then deletes `config.toml` and creates a new one, so every setting on every page is back to
its default (including hotkeys, save folder and starting with Windows). Your clips are not touched.

### Advanced options (`config.toml`)

Settings are stored in `%APPDATA%\LuxReplay\config.toml`. A few options have no checkbox. Edit the
file in Notepad; the recorder notices the change within a couple of seconds.
A value LuxReplay doesn't recognise (or a mistyped key) only resets that one setting to its default, and
the Settings window lists what it ignored; press Apply there to rewrite the file with valid values.

| Key | Default | Meaning |
| --- | --- | --- |
| `hdr_paper_white_nits` | `0` | Brightness treated as SDR white when converting HDR clips. `0` = use Windows' "SDR content brightness" setting. Raise it (try 250-300) to darken HDR clips, lower it to brighten them. |
| `debug_log` | `false` | Write `%APPDATA%\LuxReplay\luxreplay.log`. Restart LuxReplay after changing it. Leave off normally; nothing is logged or formatted while it is off. |

## Good to know

- **Use borderless-windowed or windowed mode** for games. Exclusive fullscreen can capture a black screen.
- **Clip length:** saves start on a keyframe (one every 2 seconds), so with the default keyframe interval a clip can be up to 2 seconds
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

**A clip plays without sound in some program.** Some players, browsers and chat apps
can't play lossless sound (PCM, ALAC, FLAC). Choose **AAC**, the default, under Settings > Audio for clips you share.

**No sound in clips.** The save notification says *"Clip saved WITHOUT sound"* when audio capture isn't
working. Make sure the sound is playing through your *default* playback device.

**My voice is missing when I play or share a clip.** If *Mic track* is set to *Separate audio track*, your voice is on the
second track, and most players, websites and chat apps only play the first. Pick the other track in the player (VLC:
*Audio > Audio Track*), or choose *Mixed with desktop sound* under Settings > Audio for clips you share directly.

**"no microphone" notice.** Check Windows Settings > Privacy & security > Microphone > *Let desktop apps
access your microphone*.

**Nothing happens when I press the hotkey.** Another program may already use that combination. LuxReplay
tells you at startup; pick another one in Settings.

**Black video.** The game is in exclusive fullscreen. Switch it to borderless/windowed.

**Hotkey works but the clip is empty or very short.** Wait a few seconds after starting LuxReplay (or
after a restart of the capture) so the buffer has something in it.

**Anything else.** Open the debug terminal (Settings > General) and see what it reports. For problems at startup, set `debug_log = true` in `config.toml`, restart LuxReplay, reproduce the problem,
then look at `%APPDATA%\LuxReplay\luxreplay.log`. It records which encoder was chosen and what failed.
Attach it if you open an issue.

## Uninstall

**Installed with the installer:** *Settings > Apps > Installed apps > LuxReplay > Uninstall*. It stops
LuxReplay, removes the startup entry if you had one, and asks whether to delete your settings too.

**Portable:** untick **Start LuxReplay when I sign in or unlock my PC** in Settings and press Apply, choose **Exit** from
the tray menu, then delete the LuxReplay folder and the folder `%APPDATA%\LuxReplay`.

Your saved clips are never deleted.

## Build from source

You need [Rust](https://rustup.rs) and the Visual Studio Build Tools with the **Desktop development with C++**
workload (it includes the Windows SDK, which is used to embed the icon).

```text
git clone https://github.com/LucidLuxxx/LuxReplay.git
cd LuxReplay
```

The FFmpeg libraries are not in the repository. Download
[ffmpeg-9.1-full_build-shared.zip](https://github.com/GyanD/codexffmpeg/releases/download/9.1/ffmpeg-9.1-full_build-shared.zip)
(SHA-256 `d010a19b78d5eae62dca8d4c7f195acd56dae8ed6fb85f72821edd9437da2898`) once and copy these into `third_party\ffmpeg`:

| From the zip | To `third_party\ffmpeg` |
| --- | --- |
| `include\libavcodec`, `libavformat`, `libavutil`, `libswresample` | `include\` |
| `bin\avcodec-*.dll`, `avformat-*.dll`, `avutil-*.dll`, `swresample-*.dll` | `bin\` |
| everything in `bin\` (only for the tests) | `tools\` |
| `LICENSE` | `LICENSE.txt` |

Also create `third_party\ffmpeg\VERSION.txt` with the text `9.1`. Then run `cargo build --release`, which leaves the exe,
its DLLs and the licences in `target\release`. Run the tests with `cargo test`. The release build links the C runtime statically, so it runs on a clean
Windows install without the Visual C++ Redistributable.

### How it works

| Part | File | Notes |
| --- | --- | --- |
| Screen capture | `src/capture.rs` | Windows Graphics Capture; frames stay on the GPU. The D3D11 video processor scales and converts to NV12; HDR is tone-mapped by a small pixel shader (`src/hdr.rs` holds the reference math). |
| Frame pacing | `src/pacer.rs` | Fixed-rate tick grid for constant-frame-rate output. |
| Video encode | `src/encoder.rs`, `src/ffmpeg.rs`, `src/ff/shim.c` | FFmpeg libraries. NVENC and AMF take GPU textures directly; Quick Sync and the CPU encoders get the picture through RAM. |
| Encoder settings | `src/encopts.rs` | Which settings, formats and codecs go together. |
| What this PC can do | `src/system.rs` | Tries each encoder once, and reads the GPU and monitors. |
| Audio | `src/audio.rs`, `src/mixer.rs` | WASAPI loopback + microphone, mixed on a clock into one 48 kHz stream, or kept as two in step. |
| Replay buffer | `src/ring.rs` | Rolling buffer of *encoded* packets (RAM is about bitrate x length). |
| Saving | `src/mux.rs` | Writes the packets to the chosen format without re-encoding. |
| Tray, hotkey | `src/app.rs`, `src/hotkey.rs` | Hidden window, tray icon, global hotkey. |
| Settings window | `src/settings.rs` | egui. It runs as a separate short-lived process (`LuxReplay.exe --settings`), so no UI code is loaded while you game. |
| Debug terminal | `src/debug/` | A separate process (`LuxReplay.exe --debug`). The recorder reports to it through a named pipe, only while it is open; CPU and GPU use are measured by the terminal itself. |
| Optimizer | `src/optimize/` | `plan.rs` decides what to try and judges it, `run.rs` records with the real pipeline and measures, `scene.rs` and `scene.hlsl` are the mini game. Test scene and recording run in processes of their own. |
| Start with Windows | `src/startup.rs` | Task Scheduler task via `schtasks.exe`. |
| Config | `src/config.rs` | TOML file in `%APPDATA%\LuxReplay`. |

To change the icon, replace `assets/icon.ico` (multi-size, 16-256 px) and `assets/icon64.rgba` (64x64 raw
RGBA, used in the Settings window) and rebuild.

Publishing a new version: see [docs/RELEASING.md](docs/RELEASING.md).

## License

Copyright (C) 2026 Josh

LuxReplay is free software: you can redistribute it and/or modify it under the terms of the GNU General Public License as
published by the Free Software Foundation, either version 3 of the License, or (at your option) any later version. It comes
without any warranty. See [LICENSE](LICENSE). Versions before 1.2.0 were released under the MIT License.

The downloads include unmodified
[FFmpeg](https://ffmpeg.org) 9.1 libraries (the [gyan.dev](https://www.gyan.dev/ffmpeg/builds/) full build, which contains x264),
licensed under the GPL version 3; the licence is included as `FFmpeg-LICENSE.txt`.
