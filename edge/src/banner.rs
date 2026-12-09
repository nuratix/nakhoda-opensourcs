use base64::{engine::general_purpose::STANDARD, Engine as _};
use std::io::{self, IsTerminal, Write};

pub(crate) const PRODUCT: &str = "Nakhoda Edge by Nuratix";
pub(crate) const DOCS: &str = "https://www.nuratix.com/nakhoda/docs/";
const PROJECT: &str = "https://www.nuratix.com/nakhoda/";
const SUPPORT: &str = "https://www.nuratix.com/support/";
const LOGO_SVG: &str = "https://www.nuratix.com/projects/nakhoda-logo.svg";
// Rendered from assets/branding/nakhoda-cargo-logo.svg for terminals that accept PNG.
const LOGO_PNG: &[u8] = include_bytes!("../assets/nakhoda-terminal.png");

pub(crate) fn show_startup_image() {
    let stderr = io::stderr();
    if stderr.is_terminal() && std::env::var("NAKHODA_BANNER").as_deref() == Ok("image") {
        let _ = write_image(&mut stderr.lock());
    }
}

fn write_image(out: &mut impl Write) -> io::Result<()> {
    // The in-band image only contains the bundled logo, not a downloaded file.
    writeln!(
        out,
        "\x1b]1337;File=inline=1;width=28;preserveAspectRatio=1;size={}:{}\x07",
        LOGO_PNG.len(),
        STANDARD.encode(LOGO_PNG)
    )
}

pub(crate) fn preview(image_requested: bool, terminal: bool, out: &mut impl Write) -> io::Result<()> {
    if image_requested && terminal {
        write_image(out)?;
    }
    writeln!(out, "{PRODUCT} v{}", env!("CARGO_PKG_VERSION"))?;
    writeln!(out, "Project: {PROJECT}")?;
    writeln!(out, "Docs:    {DOCS}")?;
    writeln!(out, "Support: {SUPPORT}")?;
    writeln!(out, "Logo:    {LOGO_SVG}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_only_preview_and_redirected_output_contain_no_image_controls() {
        for (requested, terminal) in [(false, true), (true, false), (false, false)] {
            let mut log = Vec::new();
            preview(requested, terminal, &mut log).unwrap();
            let output = String::from_utf8(log).unwrap();
            assert!(!output.contains('\x1b') && !output.contains('▓'));
            assert!(output.contains(PRODUCT) && output.contains(DOCS));
            assert!(output.contains(LOGO_SVG) && output.contains(SUPPORT));
        }
    }

    #[test]
    fn inline_preview_displays_the_bundled_png() {
        let mut buf = Vec::new();
        preview(true, true, &mut buf).unwrap();
        let output = String::from_utf8(buf).unwrap();
        assert!(output.starts_with("\x1b]1337;File=inline=1;width=28;"));
        let encoded = output.split_once(':').unwrap().1.split_once('\x07').unwrap().0;
        assert!(LOGO_PNG.starts_with(b"\x89PNG\r\n\x1a\n"));
        assert_eq!(STANDARD.decode(encoded).unwrap(), LOGO_PNG);
    }
}
