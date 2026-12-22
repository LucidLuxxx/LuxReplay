//! Hardware H.264 encoding through a Media Foundation encoder MFT (NVENC / AMF / Quick Sync,
//! whichever the GPU driver exposes). Input is the NV12 GPU texture, output is Annex-B H.264.

use crate::capture::fail;
use std::mem::ManuallyDrop;
use windows::core::{Interface, Result, GUID};
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::Foundation::{VARIANT_FALSE, VARIANT_TRUE};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Variant::{VARIANT, VT_BOOL, VT_UI4};

pub struct EncodedFrame {
    pub pts: i64,
    pub data: Vec<u8>,
    pub clean_point: bool,
}

pub struct VideoEncoder {
    mft: IMFTransform,
    events: IMFMediaEventGenerator,
    _manager: IMFDXGIDeviceManager,
    pub name: String,
    need_input: u32,
    frame_hns: i64,
    frame_bytes: u32,
    out_provides: bool,
    out_size: u32,
}

pub fn pack(a: u32, b: u32) -> u64 {
    ((a as u64) << 32) | b as u64
}

fn variant_u32(v: u32) -> VARIANT {
    let mut var = VARIANT::default();
    unsafe {
        let inner = &mut *var.Anonymous.Anonymous;
        inner.vt = VT_UI4;
        inner.Anonymous.ulVal = v;
    }
    var
}

fn variant_bool(b: bool) -> VARIANT {
    let mut var = VARIANT::default();
    unsafe {
        let inner = &mut *var.Anonymous.Anonymous;
        inner.vt = VT_BOOL;
        inner.Anonymous.boolVal = if b { VARIANT_TRUE } else { VARIANT_FALSE };
    }
    var
}

impl VideoEncoder {
    pub fn new(device: &ID3D11Device, w: u32, h: u32, fps: u32, bitrate: u32) -> Result<VideoEncoder> {
        unsafe {
            let in_t = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: MFVideoFormat_NV12 };
            let out_t = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: MFVideoFormat_H264 };
            let mut raw: *mut Option<IMFActivate> = std::ptr::null_mut();
            let mut count = 0u32;
            MFTEnumEx(
                MFT_CATEGORY_VIDEO_ENCODER,
                MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER,
                Some(&in_t),
                Some(&out_t),
                &mut raw,
                &mut count,
            )?;
            let mut activates: Vec<IMFActivate> = Vec::new();
            for i in 0..count as usize {
                if let Some(a) = (*raw.add(i)).clone() {
                    activates.push(a);
                }
                std::ptr::drop_in_place(raw.add(i));
            }
            if !raw.is_null() {
                CoTaskMemFree(Some(raw as *const _));
            }
            if activates.is_empty() {
                return Err(fail("no hardware H.264 encoder found (needs an NVIDIA, AMD or Intel GPU driver)"));
            }
            let mut last = fail("no encoder could be initialised");
            for act in &activates {
                let name = friendly_name(act);
                match Self::init(act, &name, device, w, h, fps, bitrate) {
                    Ok(e) => return Ok(e),
                    Err(e) => {
                        crate::log!("encoder '{}' failed to initialise: {}", name, e);
                        last = e;
                    }
                }
            }
            Err(last)
        }
    }

    unsafe fn init(
        act: &IMFActivate,
        name: &str,
        device: &ID3D11Device,
        w: u32,
        h: u32,
        fps: u32,
        bitrate: u32,
    ) -> Result<VideoEncoder> {
        let mft: IMFTransform = act.ActivateObject()?;
        let attrs = mft.GetAttributes()?;
        attrs.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)?;

        let mut token = 0u32;
        let mut mgr: Option<IMFDXGIDeviceManager> = None;
        MFCreateDXGIDeviceManager(&mut token, &mut mgr)?;
        let mgr = mgr.ok_or_else(|| fail("no DXGI device manager"))?;
        mgr.ResetDevice(device, token)?;
        mft.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, mgr.as_raw() as usize)?;

        // Output type must be set before the input type for encoders.
        let out = MFCreateMediaType()?;
        out.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        out.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)?;
        out.SetUINT32(&MF_MT_AVG_BITRATE, bitrate)?;
        out.SetUINT64(&MF_MT_FRAME_SIZE, pack(w, h))?;
        out.SetUINT64(&MF_MT_FRAME_RATE, pack(fps, 1))?;
        out.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack(1, 1))?;
        out.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        out.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)?;
        out.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
        out.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
        out.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
        out.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)?;
        mft.SetOutputType(0, &out, 0)?;

        let inp = MFCreateMediaType()?;
        inp.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        inp.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
        inp.SetUINT64(&MF_MT_FRAME_SIZE, pack(w, h))?;
        inp.SetUINT64(&MF_MT_FRAME_RATE, pack(fps, 1))?;
        inp.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack(1, 1))?;
        inp.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        inp.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
        inp.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
        mft.SetInputType(0, &inp, 0)?;

        // Rate control etc. Every setting is best-effort: drivers differ in what they accept.
        if let Ok(codec) = mft.cast::<ICodecAPI>() {
            let set = |key: &GUID, label: &str, v: VARIANT| {
                if let Err(e) = codec.SetValue(key, &v) {
                    crate::log!("  (encoder setting {} not accepted: {})", label, e);
                }
            };
            set(&CODECAPI_AVEncCommonRateControlMode, "rate control", variant_u32(eAVEncCommonRateControlMode_CBR.0 as u32));
            set(&CODECAPI_AVEncCommonMeanBitRate, "bitrate", variant_u32(bitrate));
            set(&CODECAPI_AVLowLatencyMode, "low latency", variant_bool(true));
            set(&CODECAPI_AVEncMPVGOPSize, "gop size", variant_u32(fps * 2));
            set(&CODECAPI_AVEncMPVDefaultBPictureCount, "b-frames", variant_u32(0));
        }

        mft.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0)?;
        mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
        mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;

        let events: IMFMediaEventGenerator = mft.cast()?;
        let info = mft.GetOutputStreamInfo(0)?;
        let frame_bytes = MFCalculateImageSize(&MFVideoFormat_NV12, w, h)?;
        Ok(VideoEncoder {
            mft,
            events,
            _manager: mgr,
            name: name.to_string(),
            need_input: 0,
            frame_hns: 10_000_000 / fps.max(1) as i64,
            frame_bytes,
            out_provides: info.dwFlags & MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32 != 0,
            out_size: info.cbSize.max(1 << 20),
        })
    }

    pub fn wants_input(&self) -> bool {
        self.need_input > 0
    }

    pub fn feed(&mut self, tex: &ID3D11Texture2D, pts: i64) -> Result<()> {
        unsafe {
            let buffer = MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, tex, 0, false)?;
            buffer.SetCurrentLength(self.frame_bytes)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime(pts)?;
            sample.SetSampleDuration(self.frame_hns)?;
            self.mft.ProcessInput(0, &sample, 0)?;
        }
        self.need_input = self.need_input.saturating_sub(1);
        Ok(())
    }

    /// Handle whatever the (asynchronous) encoder has to say without blocking.
    pub fn pump(&mut self, out: &mut Vec<EncodedFrame>) -> Result<()> {
        loop {
            let ev = match unsafe { self.events.GetEvent(MF_EVENT_FLAG_NO_WAIT) } {
                Ok(ev) => ev,
                Err(e) if e.code() == MF_E_NO_EVENTS_AVAILABLE => return Ok(()),
                Err(e) => return Err(e),
            };
            let ty = unsafe { ev.GetType()? };
            if ty == METransformNeedInput.0 as u32 {
                self.need_input += 1;
            } else if ty == METransformHaveOutput.0 as u32 {
                self.pull_output(out)?;
            }
        }
    }

    fn pull_output(&mut self, out: &mut Vec<EncodedFrame>) -> Result<()> {
        unsafe {
            let mut buf = MFT_OUTPUT_DATA_BUFFER {
                dwStreamID: 0,
                pSample: ManuallyDrop::new(None),
                dwStatus: 0,
                pEvents: ManuallyDrop::new(None),
            };
            if !self.out_provides {
                let s = MFCreateSample()?;
                s.AddBuffer(&MFCreateMemoryBuffer(self.out_size)?)?;
                buf.pSample = ManuallyDrop::new(Some(s));
            }
            let mut status = 0u32;
            let r = self.mft.ProcessOutput(0, std::slice::from_mut(&mut buf), &mut status);
            let sample = ManuallyDrop::take(&mut buf.pSample);
            let _events = ManuallyDrop::take(&mut buf.pEvents);
            match r {
                Ok(()) => {
                    if let Some(sample) = sample {
                        let pts = sample.GetSampleTime()?;
                        let clean_point = sample.GetUINT32(&MFSampleExtension_CleanPoint).unwrap_or(0) != 0;
                        let media = sample.ConvertToContiguousBuffer()?;
                        let mut ptr = std::ptr::null_mut();
                        let mut len = 0u32;
                        media.Lock(&mut ptr, None, Some(&mut len))?;
                        let data = std::slice::from_raw_parts(ptr, len as usize).to_vec();
                        media.Unlock()?;
                        out.push(EncodedFrame { pts, data, clean_point });
                    }
                    Ok(())
                }
                Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                    let t = self.mft.GetOutputAvailableType(0, 0)?;
                    self.mft.SetOutputType(0, &t, 0)
                }
                Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => Ok(()),
                Err(e) => Err(e),
            }
        }
    }

    /// SPS+PPS (Annex-B) as published in the output media type, if the driver provides it.
    pub fn sequence_header(&self) -> Option<Vec<u8>> {
        unsafe {
            let t = self.mft.GetOutputCurrentType(0).ok()?;
            let size = t.GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER).ok()?;
            let mut buf = vec![0u8; size as usize];
            t.GetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut buf, None).ok()?;
            Some(buf)
        }
    }

    pub fn shutdown(&mut self) {
        unsafe {
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0);
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0);
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, 0);
        }
    }
}

fn friendly_name(act: &IMFActivate) -> String {
    let mut buf = [0u16; 256];
    let mut len = 0u32;
    unsafe {
        if act.GetString(&MFT_FRIENDLY_NAME_Attribute, &mut buf, Some(&mut len)).is_ok() {
            return String::from_utf16_lossy(&buf[..(len as usize).min(buf.len())]);
        }
    }
    "unknown encoder".to_string()
}
