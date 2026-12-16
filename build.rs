use std::os::unix::fs::symlink;
use std::path::Path;

fn main() {
    // gpui's xkbcommon crate links `-lxkbcommon-x11` even on Wayland-only builds.
    // On Ubuntu/Debian systems that have the runtime `.so.0` without the `-dev` `.so` symlink,
    // provide a local linker symlink in OUT_DIR so builds succeed without extra system packages.
    let sys_so = Path::new("/usr/lib/x86_64-linux-gnu/libxkbcommon-x11.so");
    let sys_so0 = Path::new("/usr/lib/x86_64-linux-gnu/libxkbcommon-x11.so.0");
    if !sys_so.exists() && sys_so0.exists() {
        if let Ok(out_dir) = std::env::var("OUT_DIR") {
            let link_path = Path::new(&out_dir).join("libxkbcommon-x11.so");
            let _ = std::fs::remove_file(&link_path);
            if symlink(sys_so0, &link_path).is_ok() {
                println!("cargo:rustc-link-search=native={out_dir}");
            }
        }
    }
}
