#![allow(linker_messages)]

fn main() {
    #[cfg(windows)]
    {
        let mut resource = winresource::WindowsResource::new();
        resource.set_icon("assets/app-icon.ico");
        resource.set_manifest_file("assets/app.manifest");
        resource.set("ProductName", "Fluent Todo");
        resource.set("FileDescription", "Fluent Todo - 桌面待办与提醒");
        resource.set("LegalCopyright", "Copyright © 2026");
        resource
            .compile()
            .expect("failed to compile Windows resources");
    }
}
