# Changelog

## 1.2.0

- **Optimize for this PC** (Settings > Optimize, or the tray menu): answer a few questions, and a self-playing mini game tests your PC for a few minutes. LuxReplay records it with different settings, measures what each costs the game, and recommends the best quality that leaves headroom. It saves a short clip to check the real file size, then deletes it. A fixed refresh rate, G-SYNC or V-Sync doesn't affect the result. Each test leaves a report that an AI such as ChatGPT or Claude can explain. You see the result and the reasons before anything changes, and only resolution, frame rate, video encoder settings and GPU priority can change.
- **The optimizer tries encoder options in combination** (preset, multipass, adaptive quantization, B-frames, look-ahead, tuning) instead of in fixed bundles, so one option your PC can't do no longer costs you the others. It also tries another GPU priority, compares every recording with a fresh measurement of the game alone, and shows how many of the clip's frames were lost or repeated. Before it recommends 120 fps, it also records a slower game at 120 and at 60 fps and checks that the clip really gets more new frames.
- **New Settings window:** resizable, sorted into pages, and it follows the Windows light/dark theme. It also closes when you choose Exit in the tray menu.
- **Ten recording formats:** Hybrid MP4 (default), Hybrid MOV, MKV, MP4, MOV, fragmented MP4 and MOV, FLV, MPEG-TS and HLS.
- **More video encoders:** NVIDIA NVENC, AMD AMF and Intel Quick Sync, plus x264, SVT-AV1 and AOM AV1 on the processor.
- **Full encoder settings** like in OBS, replacing the Low to Ultra quality presets: rate control, keyframe interval, preset, tuning, multipass, profile, look-ahead, adaptive quantization, B-frames and custom options.
- **Choosing an encoder fills in its recommended settings**, for example the High profile for H.264 and Main for HEVC.
- **Defaults chosen for quality and compatibility:** NVIDIA cards aim for a constant quality with a ceiling that suits your monitor (40 Mbps at 1080p, 70 at 1440p, 150 at 4K), so busy scenes no longer fill the memory, and sound is AAC, which plays everywhere.
- **New installations** save to `LuxReplay-Clips` in your Videos folder (also when OneDrive or you moved it), show the mouse cursor, and leave the microphone off until you switch it on. Existing settings are not changed.
- Monitors wider than 4096 pixels get the HEVC encoder by default, because graphics cards can't encode H.264 that wide.
- The **Defaults** button resets only the page you are on.
- **Reset to default** in the tray menu puts all settings back to their defaults at once, after asking. Your clips are not touched.
- **Automatic memory limit:** LuxReplay works out how much memory your replay needs and adjusts it when you change the length or quality. You can still set it yourself.
- **Tips:** when you change a setting, a small pop-up explains it, says what else it affects and offers suggestions you can apply with one click. Switch them off on the General page.
- **Debug terminal:** a live look under the hood, opened from Settings > General or the tray menu. It shows frame rate, encoder, CPU, GPU and memory use, checks that every setting you apply really works, and compares the figures before and after. Coloured bars show how much of the processor, graphics card, memory and video memory LuxReplay uses, next to other programs and what is free, and graphs show the last minute of frame rate and bitrate. It only shows this live until you start logging to a file. When you stop logging, you can save a report that an AI such as ChatGPT or Claude can explain. LuxReplay measures nothing for it while it is closed.
- **Logging hotkey** (Settings > Hotkeys, Ctrl+Shift+F8): start and stop logging without leaving your game. The debug terminal opens minimized by itself, and the results wait in it until you look at them.
- The pause/resume hotkey is now Ctrl+Shift+F9 by default. A hotkey you set or cleared yourself stays that way.
- **Separate microphone track:** choose under Settings > Audio whether your voice is mixed into the desktop sound (as before) or saved as an audio track of its own for editing.
- **Seven audio encoders** and audio bitrates from 64 to 320 Kbps.
- **Settings only shows what works on your PC:** encoders are tried out first, and frame rates and resolutions follow your monitor. If an encoder stops working, LuxReplay switches to one that does and tells you.
- A typo in `config.toml` that makes the whole file unreadable no longer wipes your settings at the next start. Correct it and they are back.
- New file name prefix setting.
- Clips now end at the moment you press the hotkey.
- The download is larger because it includes the FFmpeg libraries.
- LuxReplay is now licensed under the GNU GPL, version 3 or later, instead of the MIT License.

## 1.1.2

- Settings: a **Browse...** button next to the save folder opens the normal Windows folder picker.
- Settings: **CPU priority** and **GPU priority** are dropdowns with five levels each, from Idle to High. Normal is now the default for new configurations.
- Improved capture scheduling and frame pacing by selecting the closest available captured frame for each output frame.
- Improved audio-thread scheduling for more consistent audio capture.

## 1.1.0

- A wrong value or typo in `config.toml` now only resets that one setting instead of all of them, and Settings lists what it ignored.
- New advanced option `gpu_priority` (`"high"` by default, `"normal"` to cost a GPU-bound game the least).

## 1.0.0

First public release.

- Rolling replay buffer (5 s to 5 min) held in RAM as encoded video; hotkey saves it to MP4 without re-encoding.
- GPU capture, scaling and hardware H.264 encoding (NVENC / AMF / Quick Sync via Media Foundation).
- Resolution (defaults to the monitor's native resolution), quality presets, 30/60/120 fps constant frame rate.
- Desktop audio and microphone mixed into one AAC track, with a clips-only mic level slider (0-400 %).
- HDR to SDR conversion on the GPU so HDR clips don't look washed out.
- Numbered monitor picker with hardware-name tooltips.
- Optional start with Windows (Task Scheduler: at logon and at workstation unlock).
- Installer (per-user, no admin needed) as well as a portable exe.
- Runs at Below Normal CPU priority by default; no logging unless `debug_log` is enabled.
- Optional pause/resume hotkey (Settings > Pause hotkey).
- "Pause recording" is remembered when LuxReplay is closed and reopened.
