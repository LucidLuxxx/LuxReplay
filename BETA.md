# Beta Plan Outline

Recreate OBS Instant replay feature as a lightweight dedicated application that has no extra bloat, focusing on minimizing gaming performance impact, while retaining all settings and features of the Instant Replay component of OBS. Gut the application GUI and rebuild new gui based off my rust-template repository.

## Notes

- The GUI isn't resizeable. If the app window is open and the user right-clicks the apps system try icon and chooses to close the app, the app window never closes even though the system tray icon disappears. Remove the current app's GUI completely so we can redisign it. I have a gui template in my rust-template repository we could use for this.
- I think we could make the app's theme self aware, following the theme of the environment or system it's running on. (dark or light).

## Settings to add

### Recording settings

- Recording format: flash video (.flv), Matroska Video (.mkv), MPEG-4 (.mp4), QuickTime (.mov), Hybrid MP4 (.mp4), Hybrid MOV (.mov), Fragmented MP4 (.mp4), Fragmented MOV (.mov), MPEG-TS (.ts), HLS (.m3u8 + .ts). The default setting for the app should be Hybrid MP4.
- Video Encoder: AOM AV1, NVIDIA NVENC H.264, NVIDIA NVENC HEVC, SVT AV1, x264. If the user has AMD or Intel it should show options for those encoders.
- Audio Encoder: FFmpeg AAC, FFmpeg ALAC (24-bit), FFmpeg FLAC (16-bit), FFmpeg Opus, FFmpeg PCM (16-bit), FFmpeg PCM (24-bit), FFmpeg PCM (32-bit float).
- Audio Bitrate: 64, 96, 128, 160, 192, 224, 256, 288, or 320 Kbps.

### Encoder settings

- Rate Control: Constant Bitrate, Constant QP, Variable Bitrate, Variable Bitrate with Target Quality, Lossless.
- Things get tricky here because changing the Rate Control also changes some of the other encoder settings completely. For example, setting the rate control to constant qp adds a setting below called Constant QP with a value such as 22. When you switch the Rate Control to Constant Bitrate the setting called Constant QP changes for a new setting called Bitrate and has a number such as 24883 Kbps. I need you (Claude) to figure out how the rest of the encoder settings will work given that some change and disappear depending on which rate control is selected.
- All the other options obs has such as Keyframe interval (seconds, 0 = auto), Preset (P1 through P7 going from lowest quality to best quality), Tuning (Ultra low latency through Ultra high quality), Multipass Mode, Profile, Look-ahead, Adaptive Quantization, B-Frames, and a section for custom encoder options. Again, I could be missing some settings because the available settings change depending on what is set in OBS so I kind of need you to figure out everything from there.

## Default options for new settings

- Recording Format: Hybrid MP4
- Video Encoder: NVIDIA NVENC H.264
- Audio Encoder: FFmpeg PCM (32-bit float)
- Rate Control: Constant QP
- Constant QP: 22
- Keyframe Interval: 2
- Preset: P5 Slow (Good Quality)
- Tuning: High Quality
- Multipass Mode: Two Pass (Quarter Resolution)
- Profile: High
- Look Ahead: Disabled
- Adaptive Quantization: Enabled
- B-Frames: 2
- Custom Encoder Options: (Blank/Empty Field)
- Audio Bitrate: 192 Kbps

## Extra Notes

- We can leave some of the stuff that's already working and doesn't go against the features we're adding.
- Replay Length slider, Resolution, Frame rate, Monitor, Save hotkey, etc. Pretty much every setting and function we already have in LuxReplay is good except for the Quality presets. With all the new recording and encoder options, we can get rid of my Quality function.
