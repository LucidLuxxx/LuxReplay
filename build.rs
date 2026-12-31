// Compiles the FFmpeg shim, links the FFmpeg DLLs (delay-loaded) and puts them next to the exe with the licences,
// and embeds assets/icon.ico (and version info). Runs only when building for Windows.
use std::path::{Path, PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/ff/shim.c");
    println!("cargo:rerun-if-changed=third_party/ffmpeg/VERSION.txt");
    println!("cargo:rerun-if-changed=third_party/ffmpeg/LICENSE.txt");
    println!("cargo:rerun-if-changed=LICENSE");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    ffmpeg();
    // (only used by my Linux-side type-check, where there is no resource compiler)
    if std::env::var_os("LUXREPLAY_SKIP_RC").is_some() {
        return;
    }
    let mut res = winresource::WindowsResource::new();
    res.set_icon("assets/icon.ico"); // becomes resource id 1
    res.set("ProductName", "LuxReplay");
    res.set("FileDescription", "LuxReplay - instant replay recorder");
    res.set("InternalName", "LuxReplay");
    res.set("OriginalFilename", "LuxReplay.exe");
    if let Err(e) = res.compile() {
        // Don't fail the whole build over a missing icon; just say so.
        println!("cargo:warning=could not embed the icon: {e}");
    }
}

fn ffmpeg() {
    let root = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("third_party/ffmpeg");
    if !root.join("VERSION.txt").exists() {
        panic!(
            "\n\nThe FFmpeg libraries are missing from third_party\\ffmpeg.\n\
             \"Build from source\" in README.md says where to get them.\n\n"
        );
    }
    cc::Build::new().file("src/ff/shim.c").include(root.join("include")).opt_level(2).warnings(false).compile("luxshim");

    // Dependencies first: the app loads them in this order (see ffmpeg::load).
    let mut dlls = Vec::new();
    println!("cargo:rustc-link-lib=dylib=delayimp");
    for lib in ["avutil", "swresample", "avcodec", "avformat"] {
        let dll = find_dll(&root.join("bin"), lib);
        let functions = FUNCTIONS.iter().find(|(l, _)| *l == lib).map_or("", |(_, f)| f);
        if !functions.is_empty() {
            println!("cargo:rustc-link-arg={}", import_library(&dll, functions).display());
            println!("cargo:rustc-link-arg=/DELAYLOAD:{dll}");
        }
        dlls.push(dll);
    }
    println!("cargo:rustc-env=LUX_FFMPEG_DLLS={}", dlls.join(";"));

    // target/<profile> is the parent of the "build" folder OUT_DIR is in; how deep below it depends on
    // the Cargo version. (Test programs load the DLLs from third_party instead, see ffmpeg::load.)
    println!("cargo:rustc-env=LUX_FFMPEG_TEST_DIR={}", root.join("bin").display());
    let out = PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    let build = out.ancestors().find(|p| p.file_name().is_some_and(|n| n == "build")).expect("OUT_DIR");
    let dir = build.parent().unwrap();
    for dll in &dlls {
        let (from, to) = (root.join("bin").join(dll), dir.join(dll));
        let same = matches!((from.metadata(), to.metadata()), (Ok(a), Ok(b)) if a.len() == b.len());
        if !same {
            std::fs::copy(&from, &to).unwrap_or_else(|e| panic!("could not copy {dll} to {}: {e}", dir.display()));
        }
    }
    // Every download has to include these.
    for (from, name) in [(root.join("../../LICENSE"), "LICENSE.txt"), (root.join("LICENSE.txt"), "FFmpeg-LICENSE.txt")] {
        std::fs::copy(&from, dir.join(name)).unwrap_or_else(|e| panic!("could not copy {} to {}: {e}", from.display(), dir.display()));
    }
}

/// The FFmpeg functions src/ff/shim.c calls. (swresample is only needed by avcodec itself.)
const FUNCTIONS: [(&str, &str); 3] = [
    (
        "avutil",
        "av_buffer_create av_buffer_ref av_buffer_unref av_channel_layout_copy av_channel_layout_default av_dict_free \
         av_dict_iterate av_dict_set av_frame_alloc av_frame_free av_frame_get_buffer av_frame_unref av_free \
         av_hwdevice_ctx_alloc av_hwdevice_ctx_init av_hwframe_ctx_alloc av_hwframe_ctx_init av_log_format_line2 \
         av_log_set_callback av_mallocz av_opt_set av_realloc_array av_strerror",
    ),
    (
        "avcodec",
        "av_new_packet av_packet_alloc av_packet_free av_packet_rescale_ts av_packet_unref avcodec_alloc_context3 \
         avcodec_find_encoder_by_name avcodec_free_context avcodec_open2 avcodec_parameters_alloc avcodec_parameters_copy \
         avcodec_parameters_free avcodec_parameters_from_context avcodec_receive_packet avcodec_send_frame \
         avcodec_find_decoder_by_name avcodec_parameters_to_context avcodec_receive_frame avcodec_send_packet",
    ),
    (
        "avformat",
        "av_interleaved_write_frame av_write_trailer avformat_alloc_output_context2 avformat_free_context \
         avformat_new_stream avformat_write_header avio_closep avio_open",
    ),
];

/// The .lib files that come with FFmpeg are in GNU format, which the Microsoft linker accepts but
/// silently refuses to delay-load. So make our own with the linker's lib.exe.
fn import_library(dll: &str, functions: &str) -> PathBuf {
    let out = PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    let (def, lib) = (out.join(format!("{dll}.def")), out.join(format!("{dll}.lib")));
    let names: Vec<&str> = functions.split_whitespace().collect();
    std::fs::write(&def, format!("LIBRARY {dll}\nEXPORTS\n{}\n", names.join("\n"))).expect("write .def file");
    let target = std::env::var("TARGET").unwrap();
    let status = cc::windows_registry::find(&target, "lib.exe")
        .expect("lib.exe (part of the Visual Studio Build Tools) was not found")
        .args(["/NOLOGO", "/MACHINE:X64"])
        .arg(format!("/DEF:{}", def.display()))
        .arg(format!("/OUT:{}", lib.display()))
        .stdout(std::process::Stdio::null())
        .status()
        .expect("run lib.exe");
    assert!(status.success(), "lib.exe failed for {dll}");
    lib
}

fn find_dll(bin: &Path, lib: &str) -> String {
    std::fs::read_dir(bin)
        .expect("third_party/ffmpeg/bin")
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .find(|n| n.starts_with(&format!("{lib}-")) && n.ends_with(".dll"))
        .unwrap_or_else(|| panic!("{lib} DLL not found in {}", bin.display()))
}
