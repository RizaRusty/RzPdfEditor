fn main() {
    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/app.ico")
            .set("ProductName", "RzPdfEditor")
            .set("FileDescription", "RzPdfEditor — PDF editor")
            .set("CompanyName", "RzPdfEditor")
            .set("FileVersion", "0.1.0.0")
            .set("ProductVersion", "0.1.0.0");
        if let Err(e) = res.compile() {
            println!("cargo:warning=winresource compile failed: {e}");
        }
    }
    slint_build::compile("ui/main.slint").expect("failed to compile ui/main.slint");
}
