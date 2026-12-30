//! O ícone e os dados que o Windows mostra nas propriedades do executável.

const ICONE: &str = "../../arte/icone.ico";

fn main() {
    println!("cargo:rerun-if-changed={ICONE}");
    println!("cargo:rerun-if-changed=build.rs");
    winresource::WindowsResource::new()
        .set_icon_with_id(ICONE, "1")
        .set("ProductName", "RustNotes")
        .set("FileDescription", "RustNotes")
        .set("OriginalFilename", "rustnotes.exe")
        .set_language(0x0416) // Português do Brasil
        .compile()
        .expect("o rc.exe do Windows SDK é necessário para compilar");
}
