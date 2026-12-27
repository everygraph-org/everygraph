// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Gzip, the one compression of the file (§ 1): one member, nothing after it, and never
//! more than a cap decoded.

use std::io::{Read, Write};

use flate2::Compression;
use flate2::bufread::GzDecoder;
use flate2::write::GzEncoder;

use everygraph_core::{index, widen};

use super::{EgmapError, malformed};

/// Level 6: zlib's default. The same bytes give the same output for one version of the
/// codec, so a build is reproducible; a new codec version may change the bytes, not
/// what they decode to.
///
/// Its room is that of [`bound`], so it does not grow.
pub(super) fn compress(data: &[u8]) -> Vec<u8> {
    let room = index(bound(widen(data.len()), 1));
    let mut encoder = GzEncoder::new(Vec::with_capacity(room), Compression::new(6));
    encoder
        .write_all(data)
        .expect("writing into a Vec does not fail");
    encoder.finish().expect("writing into a Vec does not fail")
}

/// The most bytes that `bytes` bytes take in `members` members: what `deflateBound` of zlib
/// gives, and more.
pub(super) const fn bound(bytes: u64, members: u64) -> u64 {
    bytes + bytes / 1024 + 64 * members
}

/// The bytes `data` decodes to, refused when they pass `cap`, when `data` is not one
/// whole gzip member, or when bytes follow the member.
pub(super) fn decompress(data: &[u8], cap: usize, what: &str) -> Result<Vec<u8>, EgmapError> {
    let mut decoder = GzDecoder::new(data);
    let mut out = Vec::new();
    let limit = u64::try_from(cap).map_or(u64::MAX, |c| c.saturating_add(1));
    decoder
        .by_ref()
        .take(limit)
        .read_to_end(&mut out)
        .map_err(|e| malformed(format!("{what}: not a gzip member ({e})")))?;
    if out.len() > cap {
        return Err(malformed(format!(
            "{what} decodes to more than {cap} bytes"
        )));
    }
    if !decoder.into_inner().is_empty() {
        return Err(malformed(format!("{what}: bytes follow the gzip member")));
    }
    // Reading to the end grew it past its bytes.
    out.shrink_to_fit();
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decompression_stops_at_the_cap_and_refuses_trailing_bytes() {
        let data: Vec<u8> = std::iter::repeat_n(7, 5000).collect();
        let packed = compress(&data);
        let whole = decompress(&packed, 5000, "t").unwrap();
        assert_eq!(whole, data);
        assert_eq!(whole.capacity(), data.len(), "room past its bytes");
        let above = decompress(&packed, 4999, "t").unwrap_err().to_string();
        assert!(above.contains("more than 4999 bytes"), "{above}");
        let mut twice = packed.clone();
        twice.extend_from_slice(&packed);
        assert!(decompress(&twice, 1 << 20, "t").is_err());
        assert!(decompress(&packed[..packed.len() - 1], 1 << 20, "t").is_err());
    }

    /// Bytes that do not shrink, at the sizes where a block of deflate starts.
    #[test]
    fn a_member_is_never_above_its_bound() {
        let mut state = 1_u64;
        let mut noise = Vec::new();
        for len in [0, 1, 1000, 16_383, 65_536, 1 << 20] {
            while noise.len() < len {
                state = state.wrapping_mul(0x5851_F42D_4C95_7F2D).wrapping_add(1);
                noise.push(state.to_le_bytes()[7]);
            }
            let packed = compress(&noise[..len]);
            assert!(widen(packed.len()) <= bound(widen(len), 1), "{len}");
            assert_eq!(packed.capacity(), index(bound(widen(len), 1)), "it grew");
        }
    }
}
