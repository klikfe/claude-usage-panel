fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    let mut r = winresource::WindowsResource::new();
    r.set_icon("assets/icon.ico").set("FileDescription", "Claude usage panel").set("ProductName", "Claude usage panel");
    r.compile().expect("embed icon");
}
