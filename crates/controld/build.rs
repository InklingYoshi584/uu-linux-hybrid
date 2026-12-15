use std::{env, path::PathBuf, process::Command};

fn main() {
    let directory = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo OUT_DIR"));
    build_web(&directory);
    for name in ["compat", "https"] {
        compile(&directory, name);
    }
    println!("cargo:rerun-if-changed=../../engine/wintun.c");
    let status = Command::new("i686-w64-mingw32-gcc")
        .args([
            "-Wall",
            "-Wextra",
            "-Werror",
            "-Os",
            "-shared",
            "-Wl,--kill-at",
            "-o",
        ])
        .arg(directory.join("uu-linux-hybrid-wintun.dll"))
        .args(["../../engine/wintun.c", "-liphlpapi", "-lws2_32"])
        .status()
        .expect("i686-w64-mingw32-gcc is required");
    assert!(status.success(), "could not compile the x86 TUN adapter");
}

fn build_web(directory: &std::path::Path) {
    println!("cargo:rerun-if-env-changed=UU_WEB_DIST");
    let output = directory.join("web");
    if let Some(prebuilt) = env::var_os("UU_WEB_DIST") {
        let prebuilt = PathBuf::from("../..").join(prebuilt);
        println!("cargo:rerun-if-changed={}", prebuilt.display());
        std::fs::create_dir_all(output.join("assets")).expect("create embedded asset directory");
        for name in ["index.html", "assets/app.js", "assets/app.css", "icon.png"] {
            std::fs::copy(prebuilt.join(name), output.join(name))
                .expect("copy the prebuilt Vite assets");
        }
        return;
    }
    for source in [
        "../../web/src",
        "../../web/public",
        "../../web/index.html",
        "../../web/vite.config.ts",
        "../../web/package.json",
        "../../web/package-lock.json",
    ] {
        println!("cargo:rerun-if-changed={source}");
    }
    let status = Command::new("npm")
        .current_dir("../../web")
        .args(["run", "build", "--", "--outDir"])
        .arg(output)
        .status()
        .expect("Node.js and npm are required to build the Web UI");
    assert!(
        status.success(),
        "build Web UI (install dependencies with npm --prefix web ci)"
    );
}

fn compile(directory: &std::path::Path, name: &str) {
    let source = format!("../../engine/{name}.c");
    println!("cargo:rerun-if-changed={source}");
    let status = Command::new("i686-w64-mingw32-gcc")
        .args(["-Wall", "-Wextra", "-Werror", "-Os", "-municode", "-o"])
        .arg(directory.join(format!("{name}.exe")))
        .arg(source)
        .status()
        .expect("i686-w64-mingw32-gcc is required");
    assert!(status.success(), "could not compile the x86 Windows loader");
}
