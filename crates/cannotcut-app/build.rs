//! Puts the icon, and the name and version that Properties > Details shows, into cannotcut.exe.

fn main() {
    println!("cargo:rerun-if-changed=assets/cannotcut.ico");
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut resource = winresource::WindowsResource::new();
        resource
            .set_icon("assets/cannotcut.ico")
            .set("ProductName", "cannotcut")
            .set("FileDescription", "cannotcut video editor")
            .set("CompanyName", "The cannotcut authors")
            .set("LegalCopyright", "Copyright (c) 2026 The cannotcut authors. MIT licence.")
            .set("OriginalFilename", "cannotcut.exe");
        if let Err(error) = resource.compile() {
            // A build without them still works; say why they are missing.
            println!("cargo:warning=no icon or version details in the program: {error}");
        }
    }
}
