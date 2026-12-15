use std::env;
use std::fs;
use std::path::PathBuf;

use player_build::ffmpeg_runtime;

fn fail(message: String) -> ! {
    panic!("player-media: {message}")
}

fn main() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let workspace = manifest_dir.join("../..");
    let target = env::var("TARGET").unwrap_or_else(|_| fail("cargo did not set TARGET".into()));
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").unwrap_or_else(|| fail("cargo did not set OUT_DIR".into())));

    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let link_ffmpeg = env::var_os("CARGO_FEATURE_TEST_ORACLE").is_some() || target_os == "linux";
    if link_ffmpeg {
        let prefix = ffmpeg_runtime::prefix(&workspace, &target);
        let prefix = prefix.canonicalize().unwrap_or_else(|error| {
            fail(format!(
                "no FFmpeg runtime at {} ({error}); run scripts/build-ffmpeg-vendored.sh {target}",
                prefix.display()
            ))
        });
        ffmpeg_runtime::check_prefix(&prefix, &target).unwrap_or_else(|error| fail(error));

        let modules: Vec<&str> = ffmpeg_runtime::LIBRARIES.to_vec();
        let tokens = ffmpeg_runtime::pkg_config_libs(&prefix, &modules).unwrap_or_else(|error| fail(error));
        let libraries = ffmpeg_runtime::shared_libraries(&tokens, &prefix).unwrap_or_else(|error| fail(error));

        let search = out_dir.join("ffmpeg-runtime-lib");
        if fs::symlink_metadata(&search).is_ok() {
            fs::remove_file(&search).unwrap_or_else(|error| fail(format!("cannot replace {}: {error}", search.display())));
        }
        std::os::unix::fs::symlink(prefix.join("lib"), &search)
            .unwrap_or_else(|error| fail(format!("cannot link {}: {error}", search.display())));
        println!("cargo:rustc-link-search=native={}", search.display());
        for library in libraries {
            println!("cargo:rustc-link-lib=dylib={library}");
        }
        if target_os == "macos" {
            ffmpeg_runtime::emit_macos_dev_rpath("player-media", &manifest_dir);
        }
        println!("cargo:rerun-if-changed={}", prefix.join("share/ffmpeg-build/manifest.json").display());
        println!("cargo:rerun-if-changed={}", prefix.join("include").display());
        println!("cargo:rerun-if-changed={}", prefix.join("lib").display());
    }
    if target_os == "macos" {
        for framework in ["VideoToolbox", "CoreMedia", "CoreVideo", "CoreFoundation"] {
            println!("cargo:rustc-link-lib=framework={framework}");
        }
    }

    println!("cargo:rerun-if-env-changed={}", ffmpeg_runtime::PREFIX_ENV);
}
