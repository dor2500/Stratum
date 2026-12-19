fn main() {
    println!("cargo:rerun-if-changed=res/Sfx.rc");
    println!("cargo:rerun-if-changed=res/Sfx.ico");
    println!("cargo:rerun-if-changed=res/app.manifest");
    embed_resource::compile("res/Sfx.rc", embed_resource::NONE)
        .manifest_optional()
        .unwrap();
}
