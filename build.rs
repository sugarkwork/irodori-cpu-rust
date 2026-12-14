fn main() {
    println!("cargo:rerun-if-env-changed=IRODORI_NATIVE_DIR");
    let dir = std::env::var("IRODORI_NATIVE_DIR").unwrap_or_else(|_| "native-build/Release".into());
    println!("cargo:rerun-if-changed={dir}/irodori_native.lib");
    println!("cargo:rustc-link-search=native={dir}");
    println!("cargo:rustc-link-lib=static=irodori_native");
}
