use std::{env, fs, io, path::PathBuf};

fn main() -> io::Result<()> {
    // Keep the module layout intact. A #[path] attribute on adaptive.rs
    // would resolve its nested memory module as src/memory.rs.
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    fs::create_dir_all(out.join("adaptive"))?;
    for name in ["adaptive.rs", "adaptive/memory.rs", "model.rs"] {
        let src = format!("../../../src/{name}");
        println!("cargo:rerun-if-changed={src}");
        fs::copy(src, out.join(name))?;
    }
    fs::write(
        out.join("shared.rs"),
        "#[allow(dead_code)] mod adaptive;\n#[allow(dead_code)] mod model;\n",
    )
}
