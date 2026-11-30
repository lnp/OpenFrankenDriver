fn main() {
    for lib in ["user32", "gdi32", "shell32"] {
        println!("cargo:rustc-link-lib={lib}");
    }
}
