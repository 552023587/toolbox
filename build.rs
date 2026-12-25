fn main() {
    println!("cargo:rerun-if-changed=assets/toolbox.ico");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    winresource::WindowsResource::new()
        .set_icon("assets/toolbox.ico")
        .compile()
        .expect("编译 Windows 图标资源失败");
}
