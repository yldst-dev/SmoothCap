use std::env;
use std::fs;
use std::path::{Path, PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/app-icon.ico");
    println!("cargo:rerun-if-changed=resources/windows/smoothcap.rc");
    println!("cargo:rerun-if-env-changed=SMOOTHCAP_EMBED_HOOK_DLL");
    println!("cargo:rerun-if-env-changed=SMOOTHCAP_EMBED_VK_LAYER_SO");
    println!("cargo::rustc-check-cfg=cfg(smoothcap_has_embedded_hook_dll)");
    println!("cargo::rustc-check-cfg=cfg(smoothcap_has_embedded_vk_layer)");

    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR missing"));

    if target_os == "windows" {
        embed_windows_icon_and_version(&out_dir);
        stage_optional_embedded_payload(
            "SMOOTHCAP_EMBED_HOOK_DLL",
            &out_dir.join("embedded_hook_win.dll"),
            "smoothcap_has_embedded_hook_dll",
        );
    }

    if target_os == "linux" {
        stage_optional_embedded_payload(
            "SMOOTHCAP_EMBED_VK_LAYER_SO",
            &out_dir.join("embedded_vk_layer.so"),
            "smoothcap_has_embedded_vk_layer",
        );
    }
}

fn embed_windows_icon_and_version(out_dir: &Path) {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let ico_src = manifest_dir.join("assets").join("app-icon.ico");
    let rc_src = manifest_dir
        .join("resources")
        .join("windows")
        .join("smoothcap.rc");

    let ico_dst = out_dir.join("app-icon.ico");
    fs::copy(&ico_src, &ico_dst).expect("failed to copy app-icon.ico into OUT_DIR");

    let major = env::var("CARGO_PKG_VERSION_MAJOR").unwrap_or_else(|_| "1".to_string());
    let minor = env::var("CARGO_PKG_VERSION_MINOR").unwrap_or_else(|_| "0".to_string());
    let patch = env::var("CARGO_PKG_VERSION_PATCH").unwrap_or_else(|_| "0".to_string());
    let ver_str =
        env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| format!("{major}.{minor}.{patch}"));

    let rc_template = fs::read_to_string(&rc_src).expect("failed to read smoothcap.rc template");
    let rendered_rc = rc_template
        .replace("@VER_MAJOR@", &major)
        .replace("@VER_MINOR@", &minor)
        .replace("@VER_PATCH@", &patch)
        .replace("@VER_STR@", &ver_str);

    let out_rc = out_dir.join("smoothcap.rc");
    fs::write(&out_rc, rendered_rc).expect("failed to write rendered smoothcap.rc");

    let res = embed_resource::compile(&out_rc, embed_resource::ParamsIncludeDirs([out_dir]));
    if cfg!(windows) {
        res.manifest_required().unwrap();
    } else {
        res.manifest_optional().unwrap();
    }
}

fn stage_optional_embedded_payload(env_key: &str, dest: &Path, cfg_flag: &str) {
    let Ok(src_str) = env::var(env_key) else {
        return;
    };
    if src_str.trim().is_empty() {
        return;
    }
    let src = PathBuf::from(src_str);
    println!("cargo:rerun-if-changed={}", src.display());
    if src.is_file() {
        fs::copy(&src, dest).unwrap_or_else(|e| {
            panic!(
                "failed to stage embedded payload {} -> {}: {e}",
                src.display(),
                dest.display()
            )
        });
        println!("cargo::rustc-cfg={cfg_flag}");
    }
}
