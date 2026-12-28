# Changelog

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
