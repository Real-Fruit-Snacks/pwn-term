fn main() {
    #[cfg(target_os = "windows")]
    {
        println!("cargo:rerun-if-changed=assets/pwn-term.ico");
        if std::path::Path::new("assets/pwn-term.ico").exists() {
            let mut res = winres::WindowsResource::new();
            res.set_icon("assets/pwn-term.ico");
            if let Err(err) = res.compile() {
                println!("cargo:warning=winres icon embedding skipped: {err}");
            }
        }
    }
}
