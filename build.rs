fn main() {
    #[cfg(windows)]
    {
        println!("cargo:rerun-if-changed=ui/apitty.ico");
        winresource::WindowsResource::new()
            .set_icon("ui/apitty.ico")
            .set("ProductName", "Apitty")
            .set("FileDescription", "Apitty API Workbench")
            .compile()
            .expect("Windows resource compilation failed");
    }
}
