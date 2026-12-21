fn main() {
    #[cfg(unix)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux") {
        use std::os::unix::fs::symlink;
        use std::path::Path;

        // gpui's xkbcommon crate links `-lxkbcommon-x11` even on Wayland-only builds.
        // On systems that ship the runtime `.so.0` without the `-dev` `.so` symlink,
        // provide a local linker symlink in OUT_DIR so builds succeed without extra packages.
        let lib_dirs = [
            "/usr/lib64",
            "/usr/lib/x86_64-linux-gnu",
            "/usr/lib",
            "/usr/lib/aarch64-linux-gnu",
        ];

        if lib_dirs
            .iter()
            .any(|dir| Path::new(dir).join("libxkbcommon-x11.so").exists())
        {
            return;
        }

        if let Some(sys_so0) = lib_dirs
            .iter()
            .map(|dir| Path::new(dir).join("libxkbcommon-x11.so.0"))
            .find(|p| p.exists())
            && let Ok(out_dir) = std::env::var("OUT_DIR")
        {
            let link_path = Path::new(&out_dir).join("libxkbcommon-x11.so");
            let _ = std::fs::remove_file(&link_path);
            if symlink(sys_so0, &link_path).is_ok() {
                println!("cargo:rustc-link-search=native={out_dir}");
            }
        }
    }
}
