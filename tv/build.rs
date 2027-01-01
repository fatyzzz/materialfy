fn main() {
    println!("cargo:rerun-if-changed=src/compat_glibc.c");
    println!("cargo:rustc-check-cfg=cfg(webos)");
    if std::env::var("TARGET").as_deref() != Ok("armv7-unknown-linux-gnueabi") {
        return;
    }
    println!("cargo:rustc-cfg=webos");
    let object_file = format!("{}/compat_glibc.o", std::env::var("OUT_DIR").unwrap());
    let status = std::process::Command::new("scripts/cc-webos.sh")
        .args(["-fPIC", "-O2", "-c", "src/compat_glibc.c", "-o", &object_file])
        .status()
        .expect("couldn't run webOS's gcc");
    assert!(status.success(), "compat_glibc.c didn't compile");
    // link-arg comes after libstd; as a static library the linker would drop the symbols before they are needed
    println!("cargo:rustc-link-arg={object_file}");
    println!("cargo:rustc-link-arg=-Wl,-rpath,$ORIGIN/../lib");
}
