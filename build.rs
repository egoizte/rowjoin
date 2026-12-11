//! Embeds the icon and file information into rowjoin.exe (Windows resources),
//! so the icon is visible in Explorer, shortcuts and "Open with".

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/icon.ico");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let mut res = winresource::WindowsResource::new();
    res.set_icon("assets/icon.ico")
        // The description in Cargo.toml contains Cyrillic; rc.exe may mangle it,
        // and Windows shows this field as the application name.
        .set("FileDescription", "RowJoin")
        .set("ProductName", "RowJoin");
    res.compile().expect("failed to embed Windows resources: rc.exe from the Windows SDK is required");
}
