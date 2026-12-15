pub(crate) use super::{
    data_object::{DataLayout, DataSpace},
    helpers::varint_size,
    ohdr_message::Filter,
    parser::Input,
};

use miniz_oxide::inflate::decompress_to_vec_zlib_with_limit;
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use winnow::ModalResult;
use winnow::Parser;
use winnow::binary::{le_u8, le_u16, le_u32, le_u64};
use winnow::error::{ErrMode, ParserError, StrContext};
use winnow::stream::Location;
use winnow::token::{literal, take};

use log::info;

/// ASCII C format:                 [   T,    R,    E,    E]
pub const TREE_SIGNATURE: [u8; 4] = [0x54, 0x52, 0x45, 0x45];

struct Chunk {
    address: u64,
    size: u32,
    filter_mask: u32,
}

// V1 raw-data B-trees have exactly N key/pointer pairs followed by a
// final boundary key. Only level-zero pointers address compressed data.
fn chunk_index(
    input: &mut Input,
    dimensions: &[u64],
    layout: &[u32],
    filters: usize,
) -> ModalResult<BTreeMap<[u64; 3], Chunk>> {
    let offsets = input.state.size_of_offsets();
    let mut pending = vec![(input.current_token_start() as u64, None)];
    let mut visited = BTreeSet::new();
    let mut chunks = BTreeMap::new();
    while let Some((address, expected_level)) = pending.pop() {
        if !visited.insert(address) || visited.len() > 65536 {
            return Err(ErrMode::from_input(input));
        }
        input.input.reset_to_start();
        take(address as usize).parse_next(input)?;
        literal(TREE_SIGNATURE).parse_next(input)?;
        le_u8.verify(|t| *t == 1).parse_next(input)?;
        let level = le_u8
            .verify(|l| *l <= 16 && expected_level.is_none_or(|e| e == *l))
            .parse_next(input)?;
        let entries = le_u16
            .verify(|e| *e <= 0x1000)
            .context(StrContext::Label("Tree entries used"))
            .parse_next(input)?;
        varint_size(offsets).parse_next(input)?;
        varint_size(offsets).parse_next(input)?;
        for _ in 0..entries {
            let size = le_u32.parse_next(input)?;
            let filter_mask = le_u32.parse_next(input)?;
            let mut start = [0; 3];
            for v in &mut start[..dimensions.len()] {
                *v = le_u64.parse_next(input)?;
            }
            le_u64.verify(|v| *v == 0).parse_next(input)?;
            let address = varint_size(offsets).parse_next(input)?;
            if !input.state.is_address_valid(address) {
                return Err(ErrMode::from_input(input));
            }
            if level > 0 {
                if pending.len() >= 65536 {
                    return Err(ErrMode::from_input(input));
                }
                pending.push((address, Some(level - 1)));
                continue;
            }
            let chunk = Chunk {
                address,
                size,
                filter_mask,
            };
            if filter_mask >> filters != 0
                || dimensions
                    .iter()
                    .enumerate()
                    .any(|(i, &n)| start[i] >= n || start[i] % u64::from(layout[i]) != 0)
                || chunks.len() >= 1 << 20
                || chunks.insert(start, chunk).is_some()
            {
                return Err(ErrMode::from_input(input));
            }
        }
        take(8 * (dimensions.len() + 2)).parse_next(input)?;
    }
    Ok(chunks)
}

pub(crate) fn tree(
    data_len: usize,
    data_space: DataSpace,
    data_layout: DataLayout,
    filters: Vec<Filter>,
) -> impl FnMut(&mut Input) -> ModalResult<Vec<u8>> {
    move |input| {
        let dimensionality = data_space.dimensionality as usize;
        if !(1..=3).contains(&dimensionality)
            || data_space.dimension_size.len() != dimensionality
            || data_layout.len() != dimensionality + 1
            || data_len > input.state.max_data_bytes
        {
            return Err(ErrMode::from_input(input));
        }

        let elements = data_layout
            .iter()
            .take(dimensionality)
            .try_fold(1usize, |acc, &x| acc.checked_mul(x as usize))
            .ok_or_else(|| ErrMode::Cut(winnow::error::ContextError::new()))?;

        let size = data_layout
            .get(dimensionality)
            .copied()
            .ok_or_else(|| ErrMode::assert(input, "Data layout size index out of bounds"))?
            as usize;

        info!("Tree elements: {elements}, size: {size}");

        if elements == 0 || size == 0 || size > 0x10 {
            return Err(ErrMode::Cut(winnow::error::ContextError::new()));
        }
        if filters
            .iter()
            .any(|f| matches!(f, Filter::Shuffle(width) if *width as usize != size))
        {
            return Err(ErrMode::Cut(winnow::error::ContextError::new()));
        }
        // A legal chunk may cover the entire HRTF dataset. Bound its decoded
        // bytes, independently of how the writer partitions the measurements.
        let chunk_bytes = elements
            .checked_mul(size)
            .filter(|&bytes| bytes <= 256 * 1024 * 1024)
            .ok_or_else(|| ErrMode::Cut(winnow::error::ContextError::new()))?;

        let chunks = chunk_index(
            input,
            &data_space.dimension_size,
            &data_layout,
            filters.len(),
        )?;
        let mut data = vec![0; data_len];
        for (start, entry) in chunks {
            let filter_mask = entry.filter_mask;
            input.input.reset_to_start();
            take(entry.address as usize).parse_next(input)?;
            let chunk = take(entry.size).parse_next(input)?;
            let olen = chunk_bytes;

            let enabled = |index: usize| filter_mask & (1 << index) == 0;
            let deflated = filters
                .iter()
                .enumerate()
                .any(|(i, f)| enabled(i) && matches!(f, Filter::Deflate));
            let shuffled = filters
                .iter()
                .enumerate()
                .any(|(i, f)| enabled(i) && matches!(f, Filter::Shuffle(_)));
            let output = if deflated {
                Cow::Owned(
                    decompress_to_vec_zlib_with_limit(chunk, olen)
                        .map_err(|_| ErrMode::from_input(input))?,
                )
            } else {
                Cow::Borrowed(chunk)
            };

            if output.len() != olen {
                return Err(ErrMode::from_input(input));
            }

            // Safe array access with defaults
            let dy = data_layout.get(1).copied().unwrap_or(1) as u64;
            let dz = data_layout.get(2).copied().unwrap_or(1) as u64;
            let sx = data_space.dimension_size.first().copied().unwrap_or(1);
            let sy = data_space.dimension_size.get(1).copied().unwrap_or(1);
            let sz = data_space.dimension_size.get(2).copied().unwrap_or(1);
            let dzy = dz * dy;
            let szy = sz * sy;

            let data_len = data_len as u64;
            let olen = olen as u64;
            let size = size as u64;
            let elements = elements as u64;

            match dimensionality {
                1 => {
                    for i in 0..olen {
                        let (b, x) = if shuffled {
                            (i / elements, i % elements)
                        } else {
                            (i % size, i / size)
                        };
                        let x = x + start[0];

                        if x < sx {
                            let j = x * size + b;
                            if j < data_len {
                                data[j as usize] = output[i as usize];
                            }
                        }
                    }
                }
                2 => {
                    for i in 0..olen {
                        let (b, mut x) = if shuffled {
                            (i / elements, i % elements)
                        } else {
                            (i % size, i / size)
                        };
                        let y = x % dy + start[1];
                        x = x / dy + start[0];

                        if y < sy && x < sx {
                            let j = ((x * sy + y) * size) + b;
                            if j < data_len {
                                data[j as usize] = output[i as usize];
                            }
                        }
                    }
                }
                3 => {
                    for i in 0..olen {
                        let (b, mut x) = if shuffled {
                            (i / elements, i % elements)
                        } else {
                            (i % size, i / size)
                        };
                        let z = x % dz + start[2];
                        let y = (x / dz) % dy + start[1];
                        x = (x / dzy) + start[0];

                        if z < sz && y < sy && x < sx {
                            let j = (x * szy + y * sz + z) * size + b;
                            if j < data_len {
                                data[j as usize] = output[i as usize];
                            }
                        }
                    }
                }
                _ => {
                    return Err(ErrMode::assert(input, "Invalid dimensionality"));
                }
            }
        }
        Ok(data)
    }
}
