/// DLLs only some code paths need. Loading them on first use keeps them out of the launch.
const DELAY_LOADED: [&str; 6] = [
    "ole32.dll",
    "oleaut32.dll",
    "shell32.dll",
    "shlwapi.dll",
    "advapi32.dll",
    "cabinet.dll",
];

fn main() {
    println!("cargo:rerun-if-changed=assets");

    let mut resources = winresource::WindowsResource::new();
    resources
        .set_icon("assets/iris.ico")
        .set_manifest_file("assets/app.manifest")
        .set("ProductName", "Iris")
        .set("FileDescription", "Iris")
        .set("OriginalFilename", "Iris.exe");
    resources.compile().expect("could not embed the icon and manifest");

    for dll in DELAY_LOADED {
        println!("cargo:rustc-link-arg-bins=/DELAYLOAD:{dll}");
    }
    println!("cargo:rustc-link-arg-bins=delayimp.lib");
}
