fn main() {
    let revision = std::env::var("FINICKY_REVISION").unwrap_or_else(|_| "dev".to_string());
    let build_date = std::env::var("FINICKY_BUILD_DATE").unwrap_or_else(|_| "unknown".to_string());
    println!("cargo:rustc-env=FINICKY_REVISION={revision}");
    println!("cargo:rustc-env=FINICKY_BUILD_DATE={build_date}");
    println!("cargo:rerun-if-env-changed=FINICKY_REVISION");
    println!("cargo:rerun-if-env-changed=FINICKY_BUILD_DATE");
    println!("cargo:rustc-link-lib=framework=Security");
    println!("cargo:rustc-link-lib=framework=CoreFoundation");
}
