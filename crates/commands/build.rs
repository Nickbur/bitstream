fn main() {
    // The name and the version details of bitstream-do.exe, as the player has
    // them: SignPath signs a file only when its product name and version are
    // the project's, and Explorer shows them in the file's Properties. The
    // version comes from Cargo.toml, which the player and its crates share.
    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set("ProductName", "Bitstream");
        res.set("FileDescription", "Bitstream command line");
        res.set("CompanyName", "burakov");
        res.set("LegalCopyright", "Copyright (c) 2026 Mykola Burakov");
        res.set("OriginalFilename", "bitstream-do.exe");
        res.set("InternalName", "bitstream-do");
        res.compile().expect("failed to embed Windows resources");
    }
}
