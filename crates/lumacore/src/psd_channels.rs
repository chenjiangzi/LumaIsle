//! Read PSD planes one row at a time, including ZIP prediction.
//! https://psd-tools.readthedocs.io/en/latest/_modules/psd_tools/compression.html
use std::io::{BufRead, BufReader, Read, Seek};
use flate2::{Decompress, FlushDecompress, Status};
use super::{BAD, MAX_BYTES, buffer, long, pos, short, unpack};

#[derive(Clone, Copy)]
pub(super) struct Planes {
    pub w: usize,
    pub h: usize,
    pub count: usize,
    pub depth: usize,
    pub psb: bool,
}

impl Planes {
    pub fn read(self, input: &mut (impl Read + Seek), end: u64,
                mut emit: impl FnMut(usize, usize, &[u8]) -> Result<(), String>) -> Result<(),String> {
        let method = short(input)?;
        let remaining = end.checked_sub(pos(input)?).ok_or(BAD)?;
        let rows = self.h * self.count;
        let row_bytes = self.w * (self.depth / 8);
        let expanded = rows as u64 * row_bytes as u64;
        if expanded > MAX_BYTES { return Err("PSD 通道解压后超过 1.5 GB".into()); }
        let mut row = buffer::<u8>(row_bytes)?;
        match method {
            0 => {
                if remaining < expanded { return Err(BAD.into()); }
                for i in 0..rows {
                    input.read_exact(&mut row).map_err(|_| BAD)?;
                    emit(i / self.h, i % self.h, &row)?;
                }
            }
            1 => {
                let table_bytes = rows as u64 * if self.psb { 4 } else { 2 };
                if remaining < table_bytes { return Err(BAD.into()); }
                let mut lengths = buffer::<u32>(rows)?;
                let mut total = table_bytes;
                for length in &mut lengths {
                    let count = if self.psb { long(input)? } else { short(input)? };
                    // Include a small allowance for PackBits no-op padding.
                    if count == 0 || count > row_bytes * 2 + 1024 { return Err(BAD.into()); }
                    total += count as u64;
                    if total > remaining { return Err(BAD.into()); }
                    *length = count as u32;
                }
                let mut packed = buffer::<u8>(lengths.iter().copied().max().unwrap_or(0) as usize)?;
                for (i, count) in lengths.into_iter().enumerate() {
                    let encoded = &mut packed[..count as usize];
                    input.read_exact(encoded).map_err(|_| BAD)?;
                    unpack(encoded, &mut row)?;
                    emit(i / self.h, i % self.h, &row)?;
                }
            }
            2 | 3 => {
                let mut src = BufReader::new(input.take(remaining));
                let mut z = Decompress::new(true);
                let mut scratch = Vec::new();
                let mut extra = [0; 1];
                let (mut i, mut offset) = (0, 0);
                // Demand an actual StreamEnd, even when the final scanline
                // filled our buffer exactly. This also verifies the checksum.
                loop {
                    let chunk = src.fill_buf().map_err(|_| BAD)?;
                    let (a, b) = (z.total_in(), z.total_out());
                    let dst = if i < rows { &mut row[offset..] } else { &mut extra };
                    let status = z.decompress(chunk, dst, FlushDecompress::None).map_err(|_| BAD)?;
                    let used = (z.total_in() - a) as usize;
                    let produced = (z.total_out() - b) as usize;
                    src.consume(used);
                    if z.total_out() > expanded { return Err(BAD.into()); }
                    offset += produced;
                    if offset == row.len() {
                        if method == 3 { unpredict(&mut row, self.depth, &mut scratch); }
                        emit(i / self.h, i % self.h, &row)?;
                        i += 1;
                        offset = 0;
                    }
                    if status == Status::StreamEnd {
                        if i != rows || offset != 0 || z.total_in() != remaining { return Err(BAD.into()); }
                        break;
                    }
                    if used == 0 && produced == 0 { return Err(BAD.into()); }
                }
            }
            _ => return Err("未知的 PSD 通道压缩方式".into()),
        }
        Ok(())
    }
}

// Horizontal deltas reset on every row. 16-bit deltas wrap as whole big-endian
// samples. Float rows use byte deltas over the four concatenated byte planes.
fn unpredict(row: &mut [u8], depth: usize, scratch: &mut Vec<u8>) {
    if depth == 16 {
        let mut last = 0u16;
        for pair in row.chunks_exact_mut(2) {
            last = last.wrapping_add(u16::from_be_bytes([pair[0],pair[1]]));
            pair.copy_from_slice(&last.to_be_bytes());
        }
    } else {
        for i in 1..row.len() { row[i] = row[i].wrapping_add(row[i-1]); }
        if depth == 32 {
            let w = row.len() / 4;
            scratch.resize(row.len(),0);
            for (x, pixel) in scratch.chunks_exact_mut(4).enumerate() {
                for k in 0..4 { pixel[k] = row[k*w+x]; }
            }
            row.copy_from_slice(scratch);
        }
    }
}
