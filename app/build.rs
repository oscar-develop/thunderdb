//! Embeds the icon, the version data and the manifest into the Windows executable.
//!
//! An executable with an author, a description and a version looks less suspicious to SmartScreen and
//! antivirus programs than an empty one. No UPX or any other packer is used: they would trigger
//! false positives.

fn main() {
    println!("cargo::rerun-if-changed=../assets/brand/icon.ico");
    println!("cargo::rerun-if-changed=thunderdb.manifest");
    #[cfg(windows)]
    {
        let version = env!("CARGO_PKG_VERSION");
        let mut resource = winresource::WindowsResource::new();
        resource
            .set_icon("../assets/brand/icon.ico")
            .set_manifest_file("thunderdb.manifest")
            .set("ProductName", "ThunderDB")
            .set(
                "FileDescription",
                "ThunderDB - native client for Redis, PostgreSQL and MongoDB",
            )
            .set("CompanyName", "Thundercode")
            .set(
                "LegalCopyright",
                "Copyright (c) 2026 Thundercode. MIT OR Apache-2.0",
            )
            .set("OriginalFilename", "thunderdb.exe")
            .set("InternalName", "thunderdb")
            .set("Comments", "https://thundercode.es/thunderdb")
            .set("FileVersion", version)
            .set("ProductVersion", version);
        if let Err(e) = resource.compile() {
            println!("cargo::warning=the Windows resources could not be embedded: {e}");
        }
    }
}
