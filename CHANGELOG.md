# Changelog

## 2.3.0

- **Export presets** (Settings > Presets): save a preset as a file and share it with others. The folder opens with the file selected. This replaces "Show file".
- **Test My Game** now says what to do when it is done: close the game and go back to LuxReplay. The result waits there, even if the window was closed, and the next step offers Ask AI.

## 2.2.0

- **Automatic updates** (Settings > General, off by default): when LuxReplay starts, it looks for a newer release on GitHub, checks its SHA-256, installs it and starts again. This works for the installed and the portable version.
- **Right-click to copy:** any text and link in LuxReplay's windows can be copied with the right mouse button. Text fields also offer Cut and Paste.

## 2.1.3

- **Copying and pasting:** text copied in LuxReplay's windows can now be pasted into other programs, and the other way round. Before, what had been copied earlier was pasted instead.
- **Links** in the settings open in your browser.
- **Test My Game:** if the measuring is blocked although you chose Yes, it no longer asks for permission again. It says what helps: close the game, start the test, then open the game. Switching the overlay off and on also tries again.

## 2.1.2

- **Test My Game:** the message before the test no longer switches back and forth, and its key works the whole time it is shown. It now says for any game where to start the test: in the game itself, not in a menu or lobby. If no game is found, it says so.

## 2.1.1

- **Installer:** it no longer asks for the Microsoft Visual C++ Redistributable on PCs that already have it. If you chose to install it there, its setup failed because of the newer version. LuxReplay itself hasn't changed.

## 2.1.0

- **Micro stutter warning:** while the overlay runs, a short warning appears at the top of the screen when single frames take much longer than those before them. It goes away after 2.5 seconds unless there are more. Under Settings > Overlay it can be switched off, or go on while the overlay is hidden.
- **Test My Game** (Settings > Overlay): measures your game without and with recording, for the same time each, and shows both side by side. Click Start and follow the message in your game. It has a key of its own, pauses and starts the recording by itself, and shows nothing while it measures.
- **Presets** (Settings > Presets): save your recording settings as `.lrp` files, use them again, and import those of others. With the installer, a double click on such a file adds it.
- **Ask AI** (Settings > Presets): writes a file with your hardware, your settings, what your encoders can do and a question for an AI, and opens the AI you choose. A small window on top leads through it step by step, and the presets are found as soon as you copy or download them.
- **Your PC** (Settings > Presets): graphics card, processor, memory, drives, monitors and Windows version.
- **Automatic memory:** "Most memory to use" is now a quarter of your PC's memory (at most 16 GB) unless you set it yourself. A limit you had changed stays.
- **Tour:** the first time you open the window, a short tour shows what LuxReplay can do. Settings > General shows it again.
- **User manual:** a PDF with pictures that explains every setting, how LuxReplay works, and what to do if something goes wrong. The installer adds it to the Start menu.
- "Measure as administrator" now applies at once. Before, the frame rate could stay missing until LuxReplay was started again.

## 2.0.0

LuxReplay was rewritten from scratch as a small app around OBS's own replay buffer.

- **Recording by OBS.** Screen capture, sound and encoding are done by libobs, the library behind OBS Studio. You don't need OBS installed: the needed parts are downloaded once from the official release.
- **All encoder settings OBS has,** for every encoder your PC offers, read live from OBS. *Recommended* brings back the settings LuxReplay starts with.
- **Settings apply as soon as you change them.** Most of them start the recording anew, with an empty replay.
- **Overlay** (Ctrl+Shift+F7): frame rate with 1% and 0.1% lows, GPU, encoder, CPU and memory load, temperatures, what LuxReplay itself uses, and the active encoder with its settings, as averages of the last seconds in the game. After you change a recording setting, the frame rate before it is shown for comparison. Measured with PresentMon and LibreHardwareMonitor.
- **Force SDR** for HDR monitors, OBS's own option.
- **Hotkeys** for saving (Ctrl+Shift+F10), pausing (Ctrl+Shift+F9) and the overlay.
- **Removed:** Optimize, Test My Game, Analysis, the debug terminal, tips and grades.
- **Upgrading from version 1:** settings are not carried over, so set your hotkeys, folder and encoder again. The installer now installs for your user account only. If you had installed version 1 for all users, uninstall it first.
- The license is now the GNU GPL, version 3 only.

## 1.3.0

- **Recording costs games less.** In games that run much faster than the clip, Windows now copies only the pictures the clip needs instead of every frame. In the test scene at 300 fps, recording at 60 fps cost 4 to 5% of the frame rate instead of 9%.
- **Smoother clips.** LuxReplay asked Windows for at most one picture per millisecond, which made Windows leave out frames of many games, and the clip repeated old ones. That limit is gone. Known issue: at 120 fps, and next to games that keep the graphics card fully busy, up to half of the game's frames can still be missing, so the clip repeats some.
- **Test My Game** (Settings, or the tray menu): measures your own game without and with recording, started with the logging hotkey from inside the game. Games whose protection against cheating doesn't let other programs look are counted at the monitor.
- **Analysis** (Settings, or the tray menu): explains the reports of Optimize, Test My Game and the debug terminal, with figures, reasons and suggestions you can apply with one click. Opens by itself after Test My Game, and reads older reports.
- **Optimize guides itself.** After the baselines it records LuxReplay's recommended default settings. If that runs well, it raises the quality until something gives; if not, it lowers it bit by bit until the grade is good. It knows what each setting does and what it costs, so it suspects the most likely culprit first, for example look-ahead when the game stutters, tests that, and puts the setting back if it was innocent.
- **Optimize is made to be faster.** It tests one encoder, the one that fits your answer about sharing, and only quality from 16 to 24: lower numbers grow files for a difference nobody sees, higher ones look visibly worse. If the finest settings run well, the lighter ones aren't recorded.
- **P6 and P7 of NVIDIA's H.264 encoder no longer lose frames.** These presets look ahead by themselves, even with look-ahead switched off, and held on to more frames than LuxReplay had room for: up to 47% of a clip's frames were missing. Off now means off, and there is room enough for every preset.
- Stopping a recording can no longer damage memory: NVIDIA's encoder could still look at pictures that were already freed.
- **Optimize keeps the resolution you selected** and no longer tries lower ones. The question whether clips should stay smooth or sharp is gone with that.
- **Grades:** Optimize grades every recording from A+ to F for quality and for performance and recommends the best overall grade. *Test My Game* grades your own game the same way and compares it with your last test of it, so you can change a setting and try to do better.
- **A second baseline:** Optimize also measures a bare recorder with the lowest settings there are, so that settings are only graded by what they add to it.
- **Optimize explains more.** Next to the recommendation it shows other good choices that you can apply with one click, what caused problems and what each setting costs and brings on your PC with the figures behind it, a score for how close the picture is to the original, and a table of every recording that you can sort. While it runs, the Settings window shows the current step. The report and the analysis contain all of this too.
- **CPU priority and GPU priority are gone.** They never showed a benefit in tests. A `config.toml` that still has them loads as before.
- **Every encoder has its own recommended default settings,** and choosing an encoder fills in all of them, including bitrates that suit your clips. Intel AV1 uses constant QP, and SVT-AV1 and AOM use CRF 30 and speed 8. Settings you already have are not changed.
- The marks and arrows on the Optimize and Analysis pages are no longer shown as empty boxes.
- The mini game no longer starts over several times while it finds the right speed for your PC, has tidier overlays, fades to black when it starts over, and shows a pause symbol while picture quality is compared.
- Less work in the background: sound is collected 30 instead of 100 times a second, and the check for HDR no longer goes through all monitors each time.
- The debug terminal's reports show how long Windows takes to hand over a picture.

## 1.2.0

- **Optimize for this PC** (Settings > Optimize, or the tray menu): answer a few questions, and a self-playing mini game tests your PC for a few minutes. LuxReplay records it with different settings, measures what each costs the game, and recommends the best quality that leaves headroom. It saves a short clip to check the real file size, then deletes it. A fixed refresh rate, G-SYNC or V-Sync doesn't affect the result. Each test leaves a report that an AI such as ChatGPT or Claude can explain. You see the result and the reasons before anything changes, and only resolution, frame rate, video encoder settings and GPU priority can change.
- **The optimizer tries encoder options in combination** (preset, multipass, adaptive quantization, B-frames, look-ahead, tuning) instead of in fixed bundles, so one option your PC can't do no longer costs you the others. It also tries another GPU priority, compares every recording with a fresh measurement of the game alone, and shows how many of the clip's frames were lost or repeated. Before it recommends 120 fps, it also records a slower game at 120 and at 60 fps and checks that the clip really gets more new frames.
- **New Settings window:** resizable, sorted into pages, and it follows the Windows light/dark theme. It also closes when you choose Exit in the tray menu.
- **Ten recording formats:** Hybrid MP4 (default), Hybrid MOV, MKV, MP4, MOV, fragmented MP4 and MOV, FLV, MPEG-TS and HLS.
- **More video encoders:** NVIDIA NVENC, AMD AMF and Intel Quick Sync, plus x264, SVT-AV1 and AOM AV1 on the processor.
- **Full encoder settings** like in OBS, replacing the Low to Ultra quality presets: rate control, keyframe interval, preset, tuning, multipass, profile, look-ahead, adaptive quantization, B-frames and custom options.
- **Choosing an encoder fills in its recommended settings**, for example the High profile for H.264 and Main for HEVC.
- **Defaults from OBS's own [recording guide](https://obsproject.com/kb/advanced-recording-settings-guide):** on NVIDIA cards Constant QP 20, P5, High Quality, two passes (quarter resolution), High profile, adaptive quantization and 2 B-frames; AMD, Intel and x264 get the guide's values for them. Sound is AAC, which plays everywhere. Existing settings are not changed.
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
