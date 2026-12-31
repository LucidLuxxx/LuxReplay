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
- **Optimizes itself.** One click plays a mini game, records it with different settings, and finds the best
  quality your PC can record without slowing games down.
- **Proves it in your own game.** *Test My Game* measures your game without and with recording, and a built-in analysis explains
  the result: figures, reasons, and what to change.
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
| Encoder settings | Rate control, bitrate or quality, keyframe interval, preset, tuning, multipass, profile, look-ahead, adaptive quantization, B-frames and custom options. The list changes with the encoder, and choosing another one fills in [its own recommended default settings](#recommended-default-settings). |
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
| Feedback | Beep when a clip is saved, when recording is paused / resumed, and when the hotkey starts / stops logging. |
| Tips | When you change a setting, a pop-up explains it and offers suggestions that go well with it. On by default. |

**Defaults** resets only the settings on the page you are looking at. Nothing is saved until you press **Apply**.

### Recommended default settings

Every encoder has its own. Choosing an encoder fills them in, with bitrates that suit your resolution and frame rate.

| Encoder | Rate control | Quality | Preset | Profile | Adaptive quantization | B-frames |
| --- | --- | --- | --- | --- | --- | --- |
| NVIDIA H.264 (default) | Constant QP | 20 | P5 | High | On | 2 |
| NVIDIA HEVC | Constant QP | 20 | P5 | Main | On | 2 |
| NVIDIA AV1 | Constant QP | 20 | P5 | - | On | 2 |
| AMD H.264, HEVC, AV1 | Constant QP | 20 | Quality | High (H.264) | - | 0 (H.264) |
| Intel H.264, HEVC | Target quality | 20 | TU4 | High (H.264) | - | 3 |
| Intel AV1 | Constant QP | 20 | TU4 | - | - | 3 |
| x264 | CRF | 20 | veryfast | High | - | 2 |
| SVT-AV1, AOM AV1 | CRF | 30 | 8 | - | - | - |

All of them have a keyframe every 2 seconds. The NVIDIA ones also have High Quality tuning, two passes (quarter resolution) and no
look-ahead. They follow OBS's [recording guide](https://obsproject.com/kb/advanced-recording-settings-guide) and, for encoders it doesn't
cover, what OBS uses itself; the quality of the last row follows FFmpeg's [AV1 guide](https://trac.ffmpeg.org/wiki/Encode/AV1). LuxReplay isn't affiliated with OBS.

### Optimize for this PC

**Settings > Optimize** (or the tray menu) finds the best recording settings for your PC by trying them out. Answer a few questions
(what matters most, highest frame rate, whether clips must play everywhere, and optionally how large a clip may get) and press
**Test my PC**. **Esc** cancels. Close your games first and leave the PC alone meanwhile; the picture moves fast and flashes.

A mini game plays by itself in full screen while LuxReplay records it for real. That shows how many frames per second the game loses,
whether it stutters, and whether the clip loses or repeats frames. The test guides itself, and each step depends on the last:

1. **Two baselines.** The game without any recording, and a bare recorder with the lowest settings there are. Everything after that is graded
   only by what its settings add. The game alone is measured again in between, because a graphics card slows down a little as it warms up.
2. **LuxReplay's recommended default settings.** On NVIDIA cards that is constant quality 20 and a medium preset. Your own settings are recorded too.
3. **If that gets a good grade,** the test goes up. It records the finest settings of the test. If they run well, everything lighter does too and
   needs no recording of its own. If not, it looks for the limit in between.
4. **If it gets a bad grade,** the test looks for the cause, like somebody who reads a benchmark log. Stutters point to look-ahead, lost frames
   with a full video encoder to the preset, and so on. It turns the most likely culprit down and records again. If that didn't help, the
   setting is put back and the next one is suspected. If lower quality doesn't help either, the frame rate goes down.
5. **A demanding game.** The mini game is slowed down on purpose, and the settings have to hold there too.
6. **A last check.** LuxReplay's recommended optimized settings, the best the test found, are recorded once more for longer, and a 10-second clip is saved to see how large it gets, and
   deleted again.

In between, the mini game pauses for a moment while two seconds of its picture are encoded with a few settings and compared with the original. That shows
what each option brings and how much work it is for the video encoder, so that only the promising settings are recorded.

The test took about 4 minutes on our PC. It can take up to 10 if it has to find out what is too much for your PC.

**What is tested:** the frame rate, quality from 16 to 24 (19 to 29 on AV1's longer scale) with constant QP and with variable bitrate with target quality,
the presets, multipass, look-ahead and adaptive quantization. Above 60 fps the test also checks whether more frames per second really bring new ones.

**Which encoder** depends on your answer about sharing. *Must play everywhere* tests only H.264, *Newer formats are fine* only the newest
format that your graphics card and your file format can handle. Another one is only used if that one doesn't work.

**What isn't tested,** to save time: quality outside that range, lossless, constant bitrate, B-frames, the keyframe interval and the profile. They either
don't change performance or are a poor choice for recording games. The resolution is your choice, and the test keeps it.

Every recording gets grades from 0 to 100, with letters from A+ to F:

| Grade | What it says |
| --- | --- |
| Quality | How close the clip is to the original, less something for lost and repeated frames. |
| Performance | How little the game notices beyond the bare recorder: frame rate, slowest moments, stutters, and how busy the video encoder is. |
| Overall | Both, weighted by what matters most to you, less a few points each time the files double in size. |

LuxReplay's recommended optimized settings are those with the best overall grade among the settings your answers allow and that held in every game, also the demanding one.

You then see:

- LuxReplay's recommended optimized settings, their grades next to those of your settings now, why they were chosen, and what they change compared with your settings now,
- other good choices, such as a finer picture or smaller files, each with what speaks for and against it. One click applies them,
- what was found out about your PC: what caused problems, what each setting costs and brings, and the figures behind it,
- a table of every recording, which you can sort. Those that were too much for your PC are marked, with the reason.

The picture score says how alike the clip and the original are (it is called SSIM): 1 is the original itself. The second figure is for the worst
moments, usually fast action.

**Better settings often cost the game no extra fps.** The video encoder is a separate part of the graphics card, and most of the cost
is capturing the screen. On the PC LuxReplay is developed on, a game lost 10% of its frame rate with the encoder 28% busy, and the same 10% with it
74% busy. Settings that are too high damage the clip instead: frames are lost or repeated. The result shows both.

**Lossless** can be chosen by hand. It keeps every detail, but such clips are huge (about 630 to 750 Mbps at 1080p and 60 fps in our tests) and don't play in many programs.

**Nothing changes until you press *Use these settings*** or *Use this*, and only frame rate and video encoder settings ever do.
Resolution, hotkeys, folders, sound, microphone, monitor, replay length and everything else stay as they are.

LuxReplay has no settings for CPU and GPU priority any more, because they never showed a benefit. A `config.toml` that still has them loads
as before; they are ignored.

Everything is logged from the first second. After each test, also a failed one, a report is saved in `LuxReplay-Reports` in your
Documents folder. Like the debug terminal's, it begins with instructions for an AI, so you can upload it to ChatGPT or Claude as
it is. It holds no video or sound, and your user folder's name is removed.

The game shows its frame rate in the corner. It draws as fast as it can and never waits for the monitor, so fixed refresh rates,
G-SYNC, FreeSync and V-Sync don't change the result. Windows doesn't always hand over every frame of a game, and how many are missing can
differ from one test to the next. The result says when that is the reason for repeated frames, because no setting changes it. If a frame rate limiter is active, the test works around it and tells you.

The recorder pauses during the test and starts again by itself, with an empty replay buffer. The test also works while recording is
paused; it stays paused afterwards. A test scene can't stand for every
game: if one still runs worse than you like, choose *Smooth games* and test again.

### Test My Game

**Settings > Test My Game** (or the tray menu) shows what recording costs in one of your own games.

1. Press **Test My Game**. Recording pauses by itself.
2. Open your game, go where you normally play, and press the logging hotkey (Ctrl+Shift+F8). You hear a sound.
3. Keep moving around the same way for 30 seconds (or 1 or 2 minutes). LuxReplay measures the game without recording.
4. At the second sound recording switches on, and the same time is measured again. Keep doing the same.
5. At the last, different sound you can stop playing. LuxReplay takes a few seconds to grade the picture; then the report is saved and the analysis
   waits in the Settings window.

You get two grades, on the same scales as those of Optimize:

- **Quality:** how close clips with your settings are to the original, less something for frames that were lost or repeated in your game. The picture
  itself is measured with LuxReplay's own test scene, because nobody has the original of what your game showed.
- **Performance:** how little your game notices. Here everything that recording costs counts, also the part no setting changes, so it can be
  lower than in Optimize. If the game varied too much for an honest grade, there is none.

Change a setting, press **Apply** and test again: the grades of your last test of the same game are shown next to the new ones, with what you changed.

Pressing the hotkey again cancels. The more alike both halves are, the more exact the result; if the game itself varied too much, the
analysis says so instead of guessing. The game's frame rate comes from a counter in Windows. Nothing is loaded into the game and nothing
in it is changed. If a game doesn't let other programs look, as with many protections against cheating, its frames are counted at the monitor
instead. That works in full screen and borderless; in a window, only the rest is measured then.

### Analysis

**Settings > Analysis** explains a report in plain words: a verdict, what was found and why with the figures it rests on, and
suggestions with how sure they are. Suggestions that concern LuxReplay's settings can be applied with one click. It opens by itself
after Test My Game, has the newest report of Optimize ready, and reads any older report too, also those of the debug terminal: pick one from the list or open a
file. Everything happens on your PC.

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

Save now, Settings, Optimize for this PC, Test My Game, Analyze a report, Open clips folder, Debug terminal, Pause recording, Reset to default, Exit. A paused recorder stays paused after you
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
| Optimizer | `src/optimize/` | `search.rs` decides what to try, `plan.rs` judges it, `study.rs` and `findings.rs` draw the conclusions, `run.rs` records with the real pipeline and measures, `looks.rs` compares the picture quality, `scene.rs` and `scene.hlsl` are the mini game. Test scene and recording run in processes of their own. |
| Test My Game | `src/gametest/` | Measures in a process of its own; `frames.rs` reads the game's frame counter from Windows' graphics kernel. |
| Analysis | `src/analysis/` | Reads the reports and nothing else. The rules are in `mod.rs`. |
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
