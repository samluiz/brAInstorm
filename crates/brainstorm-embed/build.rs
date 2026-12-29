//! Compiles the vendored Casilda and links it, with wlroots and the other libraries built
//! by `scripts/build-embed-deps.sh`, into one object whose only visible symbols are
//! `casilda_*`. The private copies of wayland-server, pixman and libdrm therefore never
//! replace the host's inside GTK or Mesa.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const SCRIPT: &str = "../../scripts/build-embed-deps.sh";
const SOURCES: [&str; 5] = [
    "casilda-buffer.c",
    "casilda-compositor.c",
    "casilda-content-provider.c",
    "casilda-data-source.c",
    "casilda-wayland-source.c",
];

fn main() {
    println!("cargo:rerun-if-changed=vendor/casilda");
    println!("cargo:rerun-if-changed={SCRIPT}");
    for name in [
        "BRAINSTORM_EMBED_CACHE",
        "XDG_CACHE_HOME",
        "PKG_CONFIG_PATH",
        "CC",
    ] {
        println!("cargo:rerun-if-env-changed={name}");
    }

    let prefix = prefix();
    let stamp = prefix.join("built-with.sh");
    println!("cargo:rerun-if-changed={}", stamp.display());
    if fs::read(&stamp).ok() != fs::read(SCRIPT).ok() {
        panic!(
            "\n\nThe libraries brainstorm-embed links statically are missing or out of date.\n\
             Build them once with:\n\n    scripts/build-embed-deps.sh\n\n\
             (looked in {})\n",
            prefix.display()
        );
    }

    let out = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));
    let cc = env::var("CC").unwrap_or_else(|_| "cc".into());
    let mut flags: Vec<String> = [
        "-std=gnu11",
        "-O2",
        "-fPIC",
        "-Wall",
        "-Wno-deprecated-declarations",
        "-Wno-unused-function",
        "-Ivendor/casilda",
    ]
    .map(String::from)
    .to_vec();
    for directory in [
        "include/wlroots-0.20",
        "include/pixman-1",
        "include/libdrm",
        "include",
    ] {
        flags.push(format!("-I{}", prefix.join(directory).display()));
    }
    let pkg_config =
        run(Command::new("pkg-config").args(["--cflags", "gtk4", "gio-unix-2.0", "xkbcommon"]));
    // PKG_CONFIG_SYSROOT_DIR (scripts/env.sh) also prefixes the paths of packages that are
    // installed on the system and not in the sysroot.
    let sysroot = env::var("PKG_CONFIG_SYSROOT_DIR").unwrap_or_default();
    flags.extend(pkg_config.split_whitespace().map(|flag| {
        match flag
            .strip_prefix("-I")
            .filter(|path| !sysroot.is_empty() && !Path::new(path).exists())
            .and_then(|path| path.strip_prefix(&sysroot))
        {
            Some(system) => format!("-I{system}"),
            None => flag.to_string(),
        }
    }));

    // wlroots' headers include protocol headers that its users have to generate.
    let scanner = prefix.join("bin/wayland-scanner");
    let scanner = if scanner.exists() {
        scanner
    } else {
        "wayland-scanner".into()
    };
    let protocols = prefix.join("share/wayland-protocols");
    for (xml, name) in [
        ("stable/xdg-shell/xdg-shell.xml", "xdg-shell"),
        (
            "staging/cursor-shape/cursor-shape-v1.xml",
            "cursor-shape-v1",
        ),
    ] {
        run(Command::new(&scanner)
            .arg("server-header")
            .arg(protocols.join(xml))
            .arg(out.join(format!("{name}-protocol.h"))));
    }
    flags.push(format!("-I{}", out.display()));

    let combined = out.join("casilda.o");
    let mut link = Command::new("ld");
    link.args(["-r", "-o"]).arg(&combined);
    for source in SOURCES {
        let object = out.join(Path::new(source).with_extension("o"));
        run(Command::new(&cc)
            .args(&flags)
            .arg("-c")
            .arg(Path::new("vendor/casilda").join(source))
            .arg("-o")
            .arg(&object));
        link.arg(object);
    }
    for library in ["wlroots-0.20", "wayland-server", "pixman-1", "drm"] {
        link.arg(prefix.join(format!("lib/lib{library}.a")));
    }
    run(&mut link);
    run(Command::new("objcopy")
        .args(["--wildcard", "--keep-global-symbol=casilda_*"])
        .arg(&combined));

    let archive = out.join("libmediator_casilda.a");
    let _ = fs::remove_file(&archive);
    run(Command::new("ar").arg("crs").arg(&archive).arg(&combined));
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=mediator_casilda");
    // libxkbcommon is shared on purpose: keymaps made by GTK's copy are passed to wlroots.
    // libwayland-client is the host's, as for GTK and Mesa; wlroots' unused nested
    // backend refers to it.
    for library in ["xkbcommon", "wayland-client", "ffi", "m", "rt"] {
        println!("cargo:rustc-link-lib=dylib={library}");
    }
}

/// Where the build script installs; the same rules as in the script.
fn prefix() -> PathBuf {
    let set = |name| env::var_os(name).filter(|value| !value.is_empty());
    set("BRAINSTORM_EMBED_CACHE")
        .map(PathBuf::from)
        .or_else(|| set("XDG_CACHE_HOME").map(|dir| PathBuf::from(dir).join("brainstorm-embed")))
        .or_else(|| set("HOME").map(|dir| PathBuf::from(dir).join(".cache/brainstorm-embed")))
        .expect("HOME is not set")
        .join("prefix")
}

fn run(command: &mut Command) -> String {
    let output = command
        .output()
        .unwrap_or_else(|error| panic!("cannot run {command:?}: {error}"));
    let errors = String::from_utf8_lossy(&output.stderr);
    for line in errors.lines().filter(|line| line.contains("warning:")) {
        println!("cargo:warning={line}");
    }
    assert!(
        output.status.success(),
        "{command:?} failed:\n{errors}\nDevelopment files of GTK 4 and libxkbcommon are needed; \
         on a machine with only some of them, `source scripts/env.sh` first."
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}
