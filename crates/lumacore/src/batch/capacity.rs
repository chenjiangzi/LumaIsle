//! Limit concurrent full photos separately from parallel pixel processing.
//! This is a scheduling estimate, not a reservation or a hard allocation cap.
use super::BatchOptions;
use std::path::PathBuf;

#[cfg(windows)]
fn available() -> Option<u64> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut info=MEMORYSTATUSEX {
        dwLength:std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: the output struct has its required size field and lives until return.
    (unsafe { GlobalMemoryStatusEx(&mut info) } != 0).then_some(info.ullAvailPhys)
}

#[cfg(not(windows))]
fn available() -> Option<u64> { None }

fn cap(options:&BatchOptions,threads:usize,free:u64,source:u64)->usize {
    let layers=options.export.format==crate::io::Format::Psd;
    let enhanced=options.export.super_resolution || options.export.ai_denoise>0;
    // Allow for decode, two float frames, colour conversion, model scratch
    // and packed PSD bases. Do not double-count shared model weights.
    let per_pixel=if enhanced {64} else if layers {48} else {36};
    let upper=if options.export.super_resolution {source.saturating_mul(4).min(60_000_000).max(source)}else{source};
    let cost=upper.saturating_mul(per_pixel).saturating_add(64<<20);
    ((free / 5 * 3 / cost) as usize).clamp(1,threads)
}

pub(super) fn automatic(files:&[PathBuf],options:&BatchOptions,threads:usize)->usize {
    if files.len()<2 || threads<=1 {return 1;}
    let Some(free)=available() else {return threads};
    // Sample the folder evenly. A RAW, PSD or an unreadable header uses the
    // working-pixel ceiling instead of a full decode just for scheduling.
    let n=files.len().min(16);
    let largest=(0..n).map(|i| {
        let path=&files[i*(files.len()-1)/(n-1)];
        if crate::io::is_raw_path(path) {return 60_000_000;}
        image::image_dimensions(path).map(|(w,h)|w as u64*h as u64).unwrap_or(60_000_000)
    }).max().unwrap_or(1);
    cap(options,threads,free,largest)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn small_photos_use_workers_while_large_images_respect_available_ram(){
        let mut o=BatchOptions::default();
        assert_eq!(cap(&o,4,4<<30,2_000_000),4);
        o.export.format=crate::io::Format::Psd;
        assert_eq!(cap(&o,4,3<<30,24_000_000),1);
        assert_eq!(cap(&o,4,0,60_000_000),1);
        o.export.super_resolution=true;
        assert_eq!(cap(&o,3,5<<30,15_000_000),1);
        assert_eq!(cap(&o,3,64<<30,15_000_000),3);
    }
}
