use super::super::side::{frame_maps, u32_at};
use crate::aot::Image;

fn bits(data: &[u8]) -> Vec<usize> {
    let mut result = Vec::new();
    for (i, b) in data.as_chunks::<4>().0.iter().enumerate() {
        let mut word = u32::from_le_bytes(*b);
        while word != 0 {
            result.push(i * 32 + word.trailing_zeros() as usize);
            word &= word - 1;
        }
    }
    result
}

fn decode(words: &[u8], offset: u32) -> Option<(Vec<usize>, Vec<usize>)> {
    let data = words.get((offset as usize).checked_mul(4)?..)?;
    let (header, wide, narrow) = match u32_at(data, 0)? {
        0x1_0000 => (12, u32_at(data, 1)? as usize, u32_at(data, 2)? as usize),
        value @ 0..=0xffff => (4, (value & 255) as usize, (value >> 8) as usize),
        _ => return None,
    };
    // A stack frame contains at most 65535 words. Location zero denotes RBX.
    if wide > 2048 || narrow > 4096 {
        return None;
    }
    let (values, rest) = data.get(header..)?.split_at_checked(wide.checked_mul(4)?)?;
    let references = rest.get(..narrow.checked_mul(4)?)?;
    Some((bits(values), bits(references)))
}

pub(super) fn locations(
    image: &Image<'_>,
    resume_offset: usize,
    map_offset: u32,
) -> Result<(Vec<usize>, Vec<usize>), String> {
    frame_maps(image, resume_offset)
        .and_then(|words| decode(words, map_offset))
        .ok_or_else(|| {
            format!("Invalid AOT saved-frame map {map_offset} at code offset {resume_offset:#x}.")
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_short_and_long_maps_with_original_bit_indices() {
        let words = [0x102u32, 0x8000_0001, 2, 8, 0x1_0000, 0, 2, 0, 2].map(u32::to_le_bytes);
        let words = words.as_flattened();
        assert_eq!(decode(words, 0), Some((vec![0, 31, 33], vec![3])));
        assert_eq!(decode(words, 4), Some((vec![], vec![33])));
        assert_eq!(decode(&words[..words.len() - 1], 4), None);
        assert_eq!(decode(words, u32::MAX), None);
        assert_eq!(decode(&0x1_0001u32.to_le_bytes(), 0), None);
    }
}
