//! Windows only: embed the app icon and VERSIONINFO into `courly.exe`.
//!
//! Lobby Suite checks `ProductVersion` in the executable's PE VERSIONINFO
//! when installing a Windows portable ZIP. Non-Windows builds do nothing.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../../assets/icons/icon.ico");
    println!("cargo:rerun-if-env-changed=COURLY_REQUIRE_WINRES");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut res = winresource::WindowsResource::new();
    res.set_icon("../../assets/icons/icon.ico")
        .set("ProductName", "Courly")
        .set("FileDescription", "Courly Mail and Calendar")
        .set("CompanyName", "Soflution")
        .set("OriginalFilename", "courly.exe")
        .set("InternalName", "courly");
    if let Err(error) = res.compile() {
        if std::env::var_os("COURLY_REQUIRE_WINRES").is_some() {
            println!("cargo:warning=embedding Windows resources failed: {error}");
            std::process::exit(1);
        }
        println!("cargo:warning=courly.exe built without icon/version resources: {error}");
    }
}
