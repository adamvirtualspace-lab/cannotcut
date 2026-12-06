//! Puts cannotcut's icon, and the name and version that Properties > Details shows, into
//! cannotcut-mcp.exe.

fn main() {
    println!("cargo:rerun-if-changed=../cannotcut-app/assets/cannotcut.ico");
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut resource = winresource::WindowsResource::new();
        resource
            .set_icon("../cannotcut-app/assets/cannotcut.ico")
            .set("ProductName", "cannotcut")
            .set("FileDescription", "cannotcut MCP server, for AI agents")
            .set("CompanyName", "The cannotcut authors")
            .set("LegalCopyright", "Copyright (c) 2026 The cannotcut authors. MIT licence.")
            .set("OriginalFilename", "cannotcut-mcp.exe");
        if let Err(error) = resource.compile() {
            println!("cargo:warning=no icon or version details in the program: {error}");
        }
    }
}
