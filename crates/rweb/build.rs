//! Build step for the static assets: style.css gets the font's versioned URL, and style.css and
//! app.js are gzipped once here (served with Content-Encoding: gzip to clients that accept it), so
//! the binary carries both forms and never compresses at run time. The woff2 font and the PNGs are
//! already compressed and are included as they are (src/html.rs).

use flate2::Compression;
use flate2::write::GzEncoder;
use std::io::Write;
use std::path::Path;

fn fnv1a(b: &[u8]) -> u32 {
    let mut h: u32 = 0x811c_9dc5;
    for x in b {
        h ^= u32::from(*x);
        h = h.wrapping_mul(0x0100_0193);
    }
    h
}

fn gzip(data: &[u8]) -> Vec<u8> {
    let mut e = GzEncoder::new(Vec::new(), Compression::best());
    e.write_all(data).expect("gzip in memory");
    e.finish().expect("gzip in memory")
}

fn main() {
    for f in ["style.css", "assets/app.js", "assets/fonts/GeistMono-latin.woff2"] {
        println!("cargo:rerun-if-changed={f}");
    }
    let out = std::env::var("OUT_DIR").expect("cargo sets OUT_DIR");
    let out = Path::new(&out);
    let font = std::fs::read("assets/fonts/GeistMono-latin.woff2").expect("font");
    let font_v = format!("{:08x}", fnv1a(&font));
    println!("cargo:rustc-env=RWEB_FONT_V={font_v}");
    let css = std::fs::read_to_string("style.css").expect("style.css");
    assert!(css.contains("{{FONT_URL}}"), "style.css must reference the font as {{{{FONT_URL}}}}");
    let css = css.replace("{{FONT_URL}}", &format!("/font/geist-mono.woff2?v={font_v}"));
    let js = std::fs::read("assets/app.js").expect("app.js");
    std::fs::write(out.join("style.css"), &css).expect("write css");
    std::fs::write(out.join("style.css.gz"), gzip(css.as_bytes())).expect("write css.gz");
    std::fs::write(out.join("app.js.gz"), gzip(&js)).expect("write js.gz");
}
