use paper_scene::model::{self, Properties};
use paper_scene::pkg::Package;
use paper_scene::tex::{PixelFormat, Pixels};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;
use texture_compressor::{AlphaPolicy, Effort, Format, ImageView, Settings};

fn collect(pixels: &Arc<Pixels>, out: &mut BTreeMap<usize, Arc<Pixels>>) {
    if pixels.format == PixelFormat::Rgba8 {
        out.entry(Arc::as_ptr(pixels) as usize).or_insert_with(|| pixels.clone());
    }
}

fn psnr(original: &Pixels, decoded: &Pixels) -> f64 {
    let a = &original.levels[0].data;
    let b = &decoded.levels[0].data;
    let n = a.len().min(b.len());
    let mut mse = 0.0f64;
    for i in 0..n {
        let d = f64::from(a[i]) - f64::from(b[i]);
        mse += d * d;
    }
    mse /= n.max(1) as f64;
    10.0 * (255.0f64 * 255.0 / mse.max(1e-9)).log10()
}

fn main() {
    let dir = std::env::args().nth(1).expect("scene directory");
    let dir = Path::new(&dir);
    let pkg_path = std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|entry| entry.path())
        .find(|path| path.extension().is_some_and(|ext| ext == "pkg"))
        .expect("pkg");
    let pkg = Package::open(&pkg_path).expect("pkg open");
    let model = model::load_from_dir_with(&pkg, dir, &Properties::new()).expect("model");
    let mut textures: BTreeMap<usize, Arc<Pixels>> = BTreeMap::new();
    for layer in &model.layers {
        collect(&layer.texture.pixels, &mut textures);
        if let Some(material) = &layer.material {
            for texture in material.pass.textures.iter().flatten() {
                collect(&texture.pixels, &mut textures);
            }
        }
        for effect in &layer.effects {
            for pass in &effect.passes {
                for texture in pass.textures.iter().flatten() {
                    collect(&texture.pixels, &mut textures);
                }
            }
        }
    }
    let mut list: Vec<_> = textures.values().cloned().collect();
    list.sort_by_key(|p| std::cmp::Reverse(p.bytes()));
    let total: usize = list.iter().map(|p| p.bytes()).sum();
    let big: Vec<_> = list.iter().filter(|p| p.bytes() >= 16384).collect();
    let big_total: usize = big.iter().map(|p| p.bytes()).sum();
    println!(
        "textures={} total={:.1}MiB big(>=16KiB)={} big_total={:.1}MiB",
        list.len(),
        total as f64 / 1048576.0,
        big.len(),
        big_total as f64 / 1048576.0
    );
    for pixels in &list[..list.len().min(8)] {
        println!(
            "  {}x{} levels={} bytes={:.2}MiB",
            pixels.width(),
            pixels.height(),
            pixels.levels.len(),
            pixels.bytes() as f64 / 1048576.0
        );
    }
    for effort in [Effort::Fast, Effort::Balanced, Effort::Quality] {
        let settings = Settings::new(Format::Bc7, effort).with_alpha(AlphaPolicy::Opaque);
        let started = Instant::now();
        let mut encoded_bytes = 0usize;
        let mut count = 0usize;
        let mut psnr_sum = 0.0;
        let mut psnr_n = 0usize;
        for pixels in &big {
            for level in &pixels.levels {
                let image = ImageView::rgba8(
                    &level.data,
                    level.width,
                    level.height,
                    level.width as usize * 4,
                )
                .unwrap();
                let blocks = texture_compressor::encode_parallel(image, &settings).unwrap();
                encoded_bytes += blocks.len();
                count += 1;
                if level.width * level.height >= 256 * 256 && psnr_n < 4 {
                    let compressed = Pixels {
                        format: PixelFormat::Bc7,
                        levels: vec![paper_scene::tex::MipLevel {
                            width: level.width,
                            height: level.height,
                            data: blocks,
                        }],
                    };
                    let decoded = compressed.decompressed().unwrap();
                    let single = Pixels { format: pixels.format, levels: vec![level.clone()] };
                    psnr_sum += psnr(&single, &decoded);
                    psnr_n += 1;
                }
            }
        }
        let elapsed = started.elapsed();
        println!(
            "effort={effort:?} count={count} raw={:.1}MiB encoded={:.1}MiB time={:.2}s (avg {:.1}MiB/s) psnr_avg={:.2}dB (n={})",
            big_total as f64 / 1048576.0,
            encoded_bytes as f64 / 1048576.0,
            elapsed.as_secs_f64(),
            big_total as f64 / 1048576.0 / elapsed.as_secs_f64(),
            psnr_sum / psnr_n.max(1) as f64,
            psnr_n
        );
    }
}
