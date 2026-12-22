//! HDR -> SDR conversion ("Force SDR"). With HDR on, Windows composes the desktop in linear
//! scRGB (1.0 = 80 nits, values above 1.0 = brighter than SDR white). Treating those numbers
//! as ordinary SDR pixels gives the over-bright, washed-out look. Instead we:
//!   1. rescale so that Windows' "SDR content brightness" level becomes 1.0,
//!   2. leave everything up to a knee untouched and roll highlights off smoothly (max-RGB, so
//!      colours keep their hue and nothing clips),
//!   3. encode with the sRGB curve.
//! `map_rgb` is the reference implementation of exactly what the GPU shader does (the shader
//! source below is the same maths); it exists so the behaviour can be unit tested.

pub const KNEE: f32 = 0.85;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ToneParams {
    /// Multiplier from scRGB to "relative to SDR white".
    pub scale: f32,
    pub knee: f32,
    /// Shoulder white point, in knee-relative units.
    pub w: f32,
}

impl ToneParams {
    pub fn new(sdr_white_nits: f32, peak_nits: f32) -> Self {
        let sdr = sdr_white_nits.clamp(40.0, 1000.0);
        let peak_rel = (peak_nits.clamp(200.0, 10_000.0) / sdr).max(1.5);
        ToneParams { scale: 80.0 / sdr, knee: KNEE, w: (peak_rel - KNEE) / (1.0 - KNEE) }
    }

    /// scRGB (linear) in, sRGB-encoded 0..1 out. Test-only reference for the GPU shader.
    #[cfg(test)]
    pub fn map_rgb(&self, rgb: [f32; 3]) -> [f32; 3] {
        let mut c = rgb.map(|v| v.max(0.0) * self.scale);
        let m = c[0].max(c[1]).max(c[2]);
        if m > self.knee {
            let t = (m - self.knee) / (1.0 - self.knee);
            let f = self.knee + (1.0 - self.knee) * t * (1.0 + t / (self.w * self.w)) / (1.0 + t);
            c = c.map(|v| v * f / m);
        }
        c.map(|v| srgb_encode(v.clamp(0.0, 1.0)))
    }
}

#[cfg(test)]
pub fn srgb_encode(v: f32) -> f32 {
    if v <= 0.003_130_8 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

/// Full-screen-triangle shader. Compiled at run time with D3DCompile (ships with Windows).
pub const HLSL: &str = r#"
cbuffer Params : register(b0) { float scale; float knee; float w; float pad; };
Texture2D src : register(t0);
SamplerState smp : register(s0);

struct VSOut { float4 pos : SV_Position; float2 uv : TEXCOORD0; };

VSOut vs_main(uint id : SV_VertexID) {
    VSOut o;
    float2 uv = float2((id << 1) & 2, id & 2);
    o.pos = float4(uv * float2(2.0, -2.0) + float2(-1.0, 1.0), 0.0, 1.0);
    o.uv = uv;
    return o;
}

float4 ps_main(VSOut i) : SV_Target {
    float3 c = max(src.Sample(smp, i.uv).rgb, 0.0) * scale;
    float m = max(c.r, max(c.g, c.b));
    if (m > knee) {
        float t = (m - knee) / (1.0 - knee);
        float f = knee + (1.0 - knee) * t * (1.0 + t / (w * w)) / (1.0 + t);
        c *= f / m;
    }
    c = saturate(c);
    float3 lo = c * 12.92;
    float3 hi = 1.055 * pow(c, 1.0 / 2.4) - 0.055;
    c = (c <= 0.0031308) ? lo : hi;
    return float4(c, 1.0);
}
"#;

#[cfg(test)]
mod tests {
    use super::*;

    fn p() -> ToneParams {
        ToneParams::new(200.0, 1000.0) // typical: 200-nit SDR white on a 1000-nit display
    }

    #[test]
    fn sdr_range_is_left_alone() {
        let p = p();
        // scRGB value that is exactly 0.5 relative to SDR white = 0.5 * 200 / 80 = 1.25
        let out = p.map_rgb([1.25, 1.25, 1.25]);
        let expect = srgb_encode(0.5);
        assert!((out[0] - expect).abs() < 1e-5, "{out:?} vs {expect}");
        // black stays black
        assert_eq!(p.map_rgb([0.0, 0.0, 0.0]), [0.0, 0.0, 0.0]);
    }

    #[test]
    fn sdr_white_stays_nearly_white() {
        let p = p();
        let w = p.map_rgb([2.5, 2.5, 2.5]); // exactly SDR white
        assert!(w[0] > 0.93 && w[0] < 1.0, "{w:?}");
    }

    #[test]
    fn highlights_roll_off_without_clipping_and_stay_monotonic() {
        let p = p();
        let mut prev = -1.0;
        let mut v = 0.0;
        while v < 200.0 {
            let o = p.map_rgb([v, v, v]);
            assert!(o[0] <= 1.0 && o[0] >= prev - 1e-6, "v={v} o={o:?} prev={prev}");
            prev = o[0];
            v += 0.05;
        }
        // the display's peak (1000 nits = 12.5 scRGB) lands on full white
        let peak = p.map_rgb([12.5, 12.5, 12.5]);
        assert!((peak[0] - 1.0).abs() < 1e-3, "{peak:?}");
    }

    #[test]
    fn hue_is_preserved_in_bright_saturated_colours() {
        let p = p();
        let o = p.map_rgb([20.0, 5.0, 1.0]);
        assert!(o.iter().all(|&v| v <= 1.0));
        // compare in linear light: channel ratios must match the input's
        let lin = |v: f32| ((v + 0.055) / 1.055).powf(2.4);
        let (r, g, b) = (lin(o[0]), lin(o[1]), lin(o[2]));
        assert!(((g / r) - 0.25).abs() < 0.01 && ((b / r) - 0.05).abs() < 0.01, "{o:?}");
    }

    #[test]
    fn higher_sdr_white_makes_the_clip_darker_and_params_are_sane() {
        let a = ToneParams::new(80.0, 1000.0).map_rgb([1.0, 1.0, 1.0]);
        let b = ToneParams::new(300.0, 1000.0).map_rgb([1.0, 1.0, 1.0]);
        assert!(b[0] < a[0]);
        let weird = ToneParams::new(0.0, 0.0); // garbage in must not produce NaN/inf
        assert!(weird.scale.is_finite() && weird.w.is_finite() && weird.w > 0.0);
    }
}
