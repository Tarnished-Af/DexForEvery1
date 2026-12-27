fn main() {
    #[cfg(target_os = "windows")]
    {
        if let Ok(dir) = std::env::var("FFMPEG_DIR") {
            println!("cargo:rustc-link-search=native={}\\lib", dir);
        }
        println!("cargo:rustc-link-lib=dylib=avcodec");
        println!("cargo:rustc-link-lib=dylib=avutil");
        println!("cargo:rustc-link-lib=dylib=swscale");
    }
    tauri_build::build();
}
