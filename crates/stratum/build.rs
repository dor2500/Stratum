fn main() {
    println!("cargo:rerun-if-changed=res/Stratum.rc");
    println!("cargo:rerun-if-changed=res/Stratum.ico");
    println!("cargo:rerun-if-changed=res/app.manifest");
    embed_resource::compile("res/Stratum.rc", embed_resource::NONE)
        .manifest_optional()
        .unwrap();
}
