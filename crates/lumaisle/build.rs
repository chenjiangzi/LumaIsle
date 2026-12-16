use std::{env, path::PathBuf, process::Command};

fn main() {
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    println!("cargo:rerun-if-changed=assets/lumaisle.ico");
    println!("cargo:rerun-if-changed=assets/lumaisle.rc");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let msvc = env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc");
    let obj = out.join(if msvc { "lumaisle.res" } else { "lumaisle.o" });
    let mut compiler = if msvc {
        let mut cmd = Command::new("rc.exe");
        cmd.args(["/nologo", "/fo"]).arg(&obj).arg("lumaisle.rc");
        cmd
    } else {
        let mut cmd = Command::new(env::var_os("WINDRES").unwrap_or_else(|| "windres".into()));
        cmd.args(["-i", "lumaisle.rc", "-O", "coff", "-o"]).arg(&obj);
        cmd
    };
    let status = compiler.current_dir("assets").status().expect("Windows resource compiler");
    assert!(status.success(), "Failed to embed the application icon");
    println!("cargo:rustc-link-arg-bin=LumaIsle={}", obj.display());
}
