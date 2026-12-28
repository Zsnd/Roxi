//! The window, notification area and Explorer share the same prefiltered icons.
use std::{env, fs, path::Path};

const SOURCE: &str = "assets/roxi-fox.png";

struct Image {
    width: usize,
    height: usize,
    pixels: Vec<u8>,
}

impl Image {
    fn load() -> Self {
        let decoder = png::Decoder::new(fs::File::open(SOURCE).expect("找不到 Roxi 图标"));
        let mut reader = decoder.read_info().expect("图标 PNG 格式无效");
        let mut pixels = vec![0; reader.output_buffer_size()];
        let frame = reader.next_frame(&mut pixels).expect("图标 PNG 解码失败");
        assert_eq!(frame.color_type, png::ColorType::Rgba, "图标需要透明通道");
        assert_eq!(frame.bit_depth, png::BitDepth::Eight);
        Self {
            width: frame.width as usize,
            height: frame.height as usize,
            pixels,
        }
    }

    // Integrate exact source-pixel coverage. A shorter axis gets transparent
    // padding, and fully transparent RGB never bleeds into neighboring pixels.
    fn resize(&self, size: usize) -> Vec<u8> {
        // Keep a narrow transparent gutter around the ear tips at 16 px.
        let side = self.width.max(self.height) as f64 / 0.97;
        let scale = side / size as f64;
        let weights = |len: usize| {
            let pad = (side - len as f64) / 2.0;
            (0..size)
                .map(|i| {
                    let lo = i as f64 * scale - pad;
                    let hi = lo + scale;
                    (lo.floor() as usize..(hi.ceil() as usize).min(len))
                        .map(|j| {
                            let overlap = hi.min((j + 1) as f64) - lo.max(j as f64);
                            (j, overlap / scale)
                        })
                        .collect::<Vec<_>>()
                })
                .collect::<Vec<_>>()
        };
        let cols = weights(self.width);
        let rows = weights(self.height);
        let mut result = Vec::with_capacity(size * size * 4);
        let source = self.pixels.as_chunks::<4>().0;
        for row in &rows {
            for col in &cols {
                let mut rgb = [0.0; 3];
                let mut alpha = 0.0;
                for &(y, wy) in row {
                    for &(x, wx) in col {
                        let [r, g, b, a] = source[y * self.width + x];
                        let weight = wx * wy * f64::from(a);
                        alpha += weight;
                        rgb[0] += weight * f64::from(r);
                        rgb[1] += weight * f64::from(g);
                        rgb[2] += weight * f64::from(b);
                    }
                }
                if alpha < 0.5 {
                    result.extend([0; 4]);
                } else {
                    result.extend(rgb.map(|v| (v / alpha).round() as u8));
                    result.push(alpha.round() as u8);
                }
            }
        }
        result
    }
}

fn icon(out: &Path) -> Vec<u8> {
    let source = Image::load();
    let sizes = [16u32, 20, 24, 32, 48, 64, 128, 256];
    let mut output = vec![0, 0, 1, 0, sizes.len() as u8, 0];
    let mut images = Vec::new();
    for n in sizes {
        let offset = (6 + 16 * sizes.len() + images.len()) as u32;
        let pixels = source.resize(n as usize);
        fs::write(out.join(format!("roxi-{n}.rgba")), &pixels).unwrap();
        let mut image = Vec::new();
        for field in [40, n, n * 2, 0x0020_0001, 0, n * n * 4, 0, 0, 0, 0] {
            image.extend(field.to_le_bytes());
        }
        for row in pixels.chunks_exact(n as usize * 4).rev() {
            for [r, g, b, a] in row.as_chunks::<4>().0 {
                image.extend([*b, *g, *r, *a]);
            }
        }
        // ICO AND masks are bottom-up, each row aligned to a 32-bit boundary.
        let stride = (n.div_ceil(32) * 4) as usize;
        for row in pixels.chunks_exact(n as usize * 4).rev() {
            let start = image.len();
            image.resize(start + stride, 0);
            for (x, p) in row.as_chunks::<4>().0.iter().enumerate() {
                if p[3] == 0 {
                    image[start + x / 8] |= 0x80 >> (x % 8);
                }
            }
        }
        output.extend([n as u8, n as u8, 0, 0, 1, 0, 32, 0]);
        output.extend((image.len() as u32).to_le_bytes());
        output.extend(offset.to_le_bytes());
        images.extend(image);
    }
    output.extend(images);
    output
}
fn main() {
    println!("cargo:rerun-if-changed={SOURCE}");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=Cargo.toml");
    let out = env::var_os("OUT_DIR").unwrap();
    let out = Path::new(&out);
    // Keep the ZIP compatible with existing updaters. Fresh checkouts can
    // still run tests without a prepared runtime. Empty data fails validation.
    let google = "runtime/google.mrs";
    println!("cargo:rerun-if-changed={google}");
    let bytes = match fs::read(google) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            println!("cargo:warning=Run scripts/prepare-core.ps1 before using the Windows client");
            Vec::new()
        }
        Err(e) => panic!("Cannot read {google}: {e}"),
    };
    fs::write(out.join("google.mrs"), bytes).unwrap();
    let path = out.join("roxi.ico");
    fs::write(&path, icon(out)).unwrap();
    winresource::WindowsResource::new()
        .set("ProductName", "Roxi")
        .set("FileDescription", "Roxi")
        .set("OriginalFilename", "Roxi.exe")
        .set_icon(path.to_str().unwrap())
        .compile()
        .expect("Windows SDK 资源编译失败");
}
