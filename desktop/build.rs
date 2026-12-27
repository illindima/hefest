//! Puts the icon into `Hefest.exe`. Does nothing for other systems.

fn main() -> Result<(), embed_resource::CompilationResult> {
    println!("cargo:rerun-if-changed=assets/app/app.rc");
    println!("cargo:rerun-if-changed=assets/app/Hefest.ico");
    embed_resource::compile("assets/app/app.rc", embed_resource::NONE).manifest_optional()
}
