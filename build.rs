fn main() {
    println!("cargo:rerun-if-changed=assets/iarsee.ico");
    println!("cargo:rerun-if-changed=assets/iarsee.rc");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_resource::compile("assets/iarsee.rc", embed_resource::NONE)
            .manifest_required()
            .expect("compile iarsee Windows resources");
    }
}
