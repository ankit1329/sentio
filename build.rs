// Embeds the Sentio icon and version info into both executables.
fn main() {
    println!("cargo:rerun-if-changed=assets/sentio.rc");
    println!("cargo:rerun-if-changed=assets/sentio-app.ico");
    embed_resource::compile("assets/sentio.rc", embed_resource::NONE)
        .manifest_optional()
        .unwrap();
}
