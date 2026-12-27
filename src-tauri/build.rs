fn main() {
    #[cfg(target_os = "windows")]
    {
        let mut build = cc::Build::new();
        build.file("src/ffmpeg_dec.c");
        if let Ok(dir) = std::env::var("FFMPEG_DIR") {
            build.include(format!("{}\\include", dir));
            println!("cargo:rustc-link-search=native={}\\lib", dir);
        }
        build.compile("dex_ffmpeg_dec");
        println!("cargo:rerun-if-changed=src/ffmpeg_dec.c");
        println!("cargo:rustc-link-lib=dylib=avcodec");
        println!("cargo:rustc-link-lib=dylib=avutil");
        println!("cargo:rustc-link-lib=dylib=swscale");
    }
    tauri_build::build();
}
