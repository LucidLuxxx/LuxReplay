//! Annex-B (start-code) H.264 -> AVCC (length-prefixed) conversion for MP4.

#[derive(Default, Debug, Clone, PartialEq)]
pub struct ParamSets {
    pub sps: Vec<u8>,
    pub pps: Vec<u8>,
}

pub struct AccessUnit {
    /// Length-prefixed NAL units, without SPS/PPS/AUD/filler.
    pub avcc: Vec<u8>,
    pub key: bool,
    pub sps: Option<Vec<u8>>,
    pub pps: Option<Vec<u8>>,
}

/// Split an Annex-B buffer into NAL units (start codes removed).
pub fn split_annexb(data: &[u8]) -> Vec<&[u8]> {
    // Find every "00 00 01"; a preceding 00 belongs to a 4-byte start code.
    let mut starts: Vec<(usize, usize)> = Vec::new(); // (start_code_pos, nal_begin)
    let mut i = 0;
    while i + 3 <= data.len() {
        if data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1 {
            starts.push((i, i + 3));
            i += 3;
        } else {
            i += 1;
        }
    }
    let mut out = Vec::with_capacity(starts.len());
    for (idx, &(_, begin)) in starts.iter().enumerate() {
        let mut end = if idx + 1 < starts.len() { starts[idx + 1].0 } else { data.len() };
        while end > begin && data[end - 1] == 0 {
            end -= 1; // trailing_zero_8bits / first byte of a 4-byte start code
        }
        if end > begin {
            out.push(&data[begin..end]);
        }
    }
    out
}

pub fn convert_annexb(data: &[u8]) -> AccessUnit {
    let mut avcc = Vec::with_capacity(data.len() + 16);
    let mut key = false;
    let mut sps = None;
    let mut pps = None;
    for nal in split_annexb(data) {
        match nal[0] & 0x1f {
            5 => {
                key = true;
                push_nal(&mut avcc, nal);
            }
            7 => sps = Some(nal.to_vec()),
            8 => pps = Some(nal.to_vec()),
            9 | 12 => {} // access unit delimiter, filler
            _ => push_nal(&mut avcc, nal),
        }
    }
    AccessUnit { avcc, key, sps, pps }
}

fn push_nal(out: &mut Vec<u8>, nal: &[u8]) {
    out.extend_from_slice(&(nal.len() as u32).to_be_bytes());
    out.extend_from_slice(nal);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_three_and_four_byte_start_codes() {
        let data = [0, 0, 0, 1, 0x67, 1, 2, 0, 0, 1, 0x68, 3, 0, 0, 0, 1, 0x65, 9, 9, 0];
        let nals = split_annexb(&data);
        assert_eq!(nals, vec![&[0x67u8, 1, 2][..], &[0x68, 3][..], &[0x65, 9, 9][..]]);
    }

    #[test]
    fn converts_and_detects_keyframes() {
        let idr = [0, 0, 0, 1, 0x09, 0xf0, 0, 0, 0, 1, 0x67, 1, 2, 0, 0, 0, 1, 0x68, 3, 0, 0, 0, 1, 0x65, 9, 9, 9];
        let au = convert_annexb(&idr);
        assert!(au.key);
        assert_eq!(au.sps.as_deref(), Some(&[0x67u8, 1, 2][..]));
        assert_eq!(au.pps.as_deref(), Some(&[0x68u8, 3][..]));
        assert_eq!(au.avcc, vec![0, 0, 0, 4, 0x65, 9, 9, 9]);

        let p = [0, 0, 1, 0x41, 5, 6];
        let au = convert_annexb(&p);
        assert!(!au.key);
        assert_eq!(au.avcc, vec![0, 0, 0, 3, 0x41, 5, 6]);
    }
}
