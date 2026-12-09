use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=icons");
    println!("cargo:rerun-if-env-changed=GHOSTTY_VT_DIR");
    // GPUI takes the window and taskbar icon from resource id 1.
    #[cfg(windows)]
    embed_resource::compile(
        "icons/icon.rc",
        embed_resource::ParamsIncludeDirs(["icons"]),
    )
    .manifest_optional()
    .unwrap();
    ghostty();
}

const VERSION: &str = "1.0.2";
const ZIG_VERSION: &str = "0.17.1";

/// Links libghostty-vt 1.0 statically: Apple's from the release's XCFramework, elsewhere built
/// with Zig 0.17 from the release's source and dependency tarballs. Every download is checked
/// against its SHA-256 from the release's signed SHA256SUMS. GHOSTTY_VT_DIR keeps the library
/// out of the target directory, so a clean build or CI's cache can reuse it.
fn ghostty() {
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap();
    let root = match std::env::var_os("GHOSTTY_VT_DIR") {
        Some(d) => PathBuf::from(d),
        None => PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("ghostty-vt"),
    };
    let dir = root.join(VERSION);
    let (lib, file) = match os.as_str() {
        "macos" => (
            "ghostty-vt.xcframework/macos-arm64_x86_64",
            "libghostty-vt.a",
        ),
        "windows" => ("lib", "ghostty-vt-static.lib"),
        _ => ("lib", "libghostty-vt.a"),
    };
    if !dir.join(lib).join(file).exists() {
        if os != "macos" {
            let version = Command::new("zig")
                .arg("version")
                .output()
                .unwrap_or_else(|e| {
                    panic!("Zig {ZIG_VERSION} is required to build libghostty-vt: {e}")
                });
            let found = String::from_utf8_lossy(&version.stdout);
            assert!(
                version.status.success() && found.trim() == ZIG_VERSION,
                "Building libghostty-vt requires Zig {ZIG_VERSION}; `zig version` returned {status} ({found:?})",
                status = version.status,
                found = found.trim(),
            );
        }
        // Built beside and moved into place whole, so a broken or concurrent build leaves no half.
        let tmp = root.join(format!("{VERSION}.{}", std::process::id()));
        let (src, out) = (tmp.join("src"), tmp.join("out"));
        // Failed builds' trees; a concurrent first build sharing GHOSTTY_VT_DIR would fail once.
        for e in std::fs::read_dir(&root).into_iter().flatten().flatten() {
            if e.file_name()
                .to_string_lossy()
                .starts_with(&format!("{VERSION}."))
            {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
        std::fs::create_dir_all(&src).unwrap();
        if os == "macos" {
            let zip = format!("ghostty-vt-{VERSION}.xcframework.zip");
            fetch(
                &src,
                &zip,
                "15477209ce86ad1c944f217e925c84acf796ecc51aba7a935aaa1a7769890bd6",
            );
            run(Command::new("unzip")
                .arg("-q")
                .arg(src.join(zip))
                .arg("-d")
                .arg(&out));
        } else {
            for (name, sha) in [
                (
                    format!("libghostty-vt-{VERSION}.tar.gz"),
                    "1dcafa8a3357f3a6bbf4f2696e61de611400c5469518716793dfffd35f008b3e",
                ),
                (
                    format!("libghostty-vt-{VERSION}-deps.tar.gz"),
                    "c56156dbea82fdf71f13bf0d704cdf4393b6a04208d7f9691e0d7f60c7f9ca4d",
                ),
            ] {
                fetch(&src, &name, sha);
                // Relative paths: Git's tar on Windows reads C: as a remote host.
                run(Command::new("tar").current_dir(&src).args(["-xzf", &name]));
            }
            // Zig 0.17 can crash on a global cache that is not new and empty.
            run(Command::new("zig")
                .current_dir(src.join(format!("libghostty-vt-{VERSION}")))
                .env("ZIG_GLOBAL_CACHE_DIR", tmp.join("zig-global"))
                .env("ZIG_LOCAL_CACHE_DIR", tmp.join("zig-local"))
                // Ghostty reads its version from the enclosing git repo and panics on our release tag.
                .env("GIT_CEILING_DIRECTORIES", &src)
                .args(["build", "--system"])
                .arg(format!("../libghostty-vt-{VERSION}-deps"))
                .args(["-Doptimize=ReleaseFast", "-Dcpu=baseline", "-Dstrip=true"])
                .arg("--prefix")
                .arg(&out));
        }
        // Another build may have won the race; its library is as good.
        if let Err(e) = std::fs::rename(&out, &dir) {
            assert!(dir.join(lib).join(file).exists(), "{}: {e}", dir.display());
        }
        let _ = std::fs::remove_dir_all(&tmp);
    }
    let headers = if os == "macos" {
        dir.join(lib).join("Headers")
    } else {
        dir.join("include")
    };
    let layout = "src/terminal/ghostty/layout.c";
    println!("cargo:rerun-if-changed={layout}");
    cc::Build::new()
        .std("c11")
        .include(headers)
        .file(layout)
        .compile("detached_ghostty_layout");
    println!("cargo:rustc-link-search=native={}", dir.join(lib).display());
    if os == "windows" {
        println!("cargo:rustc-link-lib=static=ghostty-vt-static");
        // What the Zig standard library in it calls.
        println!("cargo:rustc-link-lib=ntdll");
        println!("cargo:rustc-link-lib=kernel32");
    } else {
        println!("cargo:rustc-link-lib=static=ghostty-vt");
    }
}

/// Downloads `name` from the release into `dir`, checked against its pinned SHA-256.
fn fetch(dir: &Path, name: &str, sha256: &str) {
    use sha2::Digest;
    let path = dir.join(name);
    run(Command::new("curl")
        .current_dir(dir)
        .args(["-fsSL", "--retry", "3", "-o", name])
        .arg(format!(
            "https://release.files.ghostty.org/libghostty-vt/{VERSION}/{name}"
        )));
    let hash = sha2::Sha256::digest(std::fs::read(&path).unwrap());
    assert_eq!(
        hash.iter().map(|b| format!("{b:02x}")).collect::<String>(),
        sha256,
        "{name} does not match its pinned hash"
    );
}

fn run(c: &mut Command) {
    let status = c.status();
    let hint = match c.get_program() == "zig" {
        true => {
            "\nZig 0.17 builds libghostty-vt here: put zig on PATH, or a built one in GHOSTTY_VT_DIR/<version>"
        }
        false => "",
    };
    assert!(
        status.as_ref().is_ok_and(|s| s.success()),
        "{c:?}: {status:?}{hint}"
    );
}
