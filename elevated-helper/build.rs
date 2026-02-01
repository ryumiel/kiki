use winres::WindowsResource;

fn main() {
    WindowsResource::new()
        .set_manifest_file("jarvis-elevated-helper.manifest")
        .compile()
        .unwrap();
}
