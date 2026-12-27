//! Gives vanta.exe its icon and the details Windows shows about a file.
fn main() {
    println!("cargo:rerun-if-changed=assets/vanta.ico");
    let mut r = winresource::WindowsResource::new();
    r.set_icon("assets/vanta.ico").set("ProductName", "Vanta").set("FileDescription", "Vanta");
    r.compile().expect("the Windows SDK's resource compiler is needed");
}
