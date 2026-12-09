use base64::{engine::general_purpose::STANDARD, Engine as _};
use std::io::{self, IsTerminal, Write};
#[cfg(unix)]
use std::os::fd::AsRawFd;

pub(crate) const PRODUCT: &str = "Nakhoda Edge by Nuratix";
pub(crate) const DOCS: &str = "https://www.nuratix.com/nakhoda/docs/";
const PROJECT: &str = "https://www.nuratix.com/nakhoda/";
const SUPPORT: &str = "https://www.nuratix.com/support/";
const LOGO_SVG: &str = "https://www.nuratix.com/projects/nakhoda-logo.svg";
const LOGO_PNG: &[u8] = include_bytes!("../assets/nakhoda-terminal.png");
// Drawn from assets/branding/nakhoda-cargo-logo.png using blue Unicode half blocks.
const LOGO_ANSI: &str = include_str!("../assets/nakhoda-terminal.ansi");
const ANSI_COLUMNS: u16 = 42;

#[derive(Clone, Copy)]
pub(crate) enum Mode {
    Ansi,
    Image,
    Text,
}

pub(crate) fn show_startup_art() {
    let stderr = io::stderr();
    let mode = match std::env::var("NAKHODA_BANNER").as_deref() {
        Ok("off" | "text") => Mode::Text,
        Ok("image") => Mode::Image,
        _ => Mode::Ansi,
    };
    let mut output = stderr.lock();
    let caps = capabilities(&output);
    let _ = write_art(mode, caps, &mut output);
}

pub(crate) fn preview(mode: Mode) -> io::Result<()> {
    let stdout = io::stdout();
    let mut output = stdout.lock();
    let caps = capabilities(&output);
    write_art(mode, caps, &mut output)?;
    writeln!(output, "{PRODUCT} v{}", env!("CARGO_PKG_VERSION"))?;
    writeln!(output, "Project: {PROJECT}")?;
    writeln!(output, "Docs:    {DOCS}")?;
    writeln!(output, "Support: {SUPPORT}")?;
    writeln!(output, "Logo:    {LOGO_SVG}")
}

#[derive(Clone, Copy)]
struct Capabilities {
    terminal: bool,
    columns: Option<u16>,
    allow_color: bool,
}

#[cfg(unix)]
fn capabilities(stream: &(impl IsTerminal + AsRawFd)) -> Capabilities {
    let terminal = stream.is_terminal();
    let columns = if terminal {
        let mut size = libc::winsize {
            ws_row: 0,
            ws_col: 0,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        // SAFETY: the fd is borrowed from the live output stream, and TIOCGWINSZ
        // writes at most one winsize into the initialized, writable size variable.
        let status = unsafe { libc::ioctl(stream.as_raw_fd(), libc::TIOCGWINSZ, &mut size) };
        (status == 0 && size.ws_col != 0).then_some(size.ws_col)
    } else {
        None
    };
    Capabilities {
        terminal,
        columns,
        allow_color: allow_color(),
    }
}

#[cfg(not(unix))]
fn capabilities(stream: &impl IsTerminal) -> Capabilities {
    Capabilities {
        terminal: stream.is_terminal(),
        columns: None,
        allow_color: allow_color(),
    }
}

fn allow_color() -> bool {
    std::env::var_os("TERM").as_deref() != Some(std::ffi::OsStr::new("dumb"))
        && std::env::var_os("NO_COLOR").map_or(true, |value| value.is_empty())
}

fn write_art(mode: Mode, caps: Capabilities, out: &mut impl Write) -> io::Result<()> {
    if !caps.terminal || !caps.allow_color {
        return Ok(());
    }
    match mode {
        // Leave one spare column to avoid triggering right-edge terminal wrapping.
        Mode::Ansi if caps.columns.is_some_and(|cols| cols > ANSI_COLUMNS) => {
            out.write_all(LOGO_ANSI.as_bytes())
        }
        Mode::Image => writeln!(
            out,
            "\x1b]1337;File=inline=1;width=28;preserveAspectRatio=1;size={}:{}\x07",
            LOGO_PNG.len(),
            STANDARD.encode(LOGO_PNG)
        ),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ansi_art_matches_asset_and_has_safe_width_and_color_sequences() {
        let mut output = Vec::new();
        let caps = Capabilities { terminal: true, columns: Some(48), allow_color: true };
        write_art(Mode::Ansi, caps, &mut output).unwrap();
        assert_eq!(output, LOGO_ANSI.as_bytes());
        let mut max_width = 0;
        for row in LOGO_ANSI.lines() {
            let row = row.strip_prefix("\x1b[38;2;47;124;255m")
                .unwrap().strip_suffix("\x1b[0m").unwrap();
            assert!(row.chars().all(|c| matches!(c, ' ' | '▀' | '▄' | '█')));
            max_width = max_width.max(row.chars().count());
        }
        assert_eq!(max_width, usize::from(ANSI_COLUMNS));
    }

    #[test]
    fn text_narrow_dumb_and_redirected_outputs_have_no_art() {
        let caps = Capabilities { terminal: true, columns: Some(48), allow_color: true };
        for (mode, caps) in [
            (Mode::Text, caps),
            (Mode::Ansi, Capabilities { columns: Some(ANSI_COLUMNS), ..caps }),
            (Mode::Ansi, Capabilities { columns: None, ..caps }),
            (Mode::Ansi, Capabilities { allow_color: false, ..caps }),
            (Mode::Ansi, Capabilities { terminal: false, ..caps }),
            (Mode::Image, Capabilities { terminal: false, ..caps }),
        ] {
            let mut output = Vec::new();
            write_art(mode, caps, &mut output).unwrap();
            assert!(output.is_empty());
        }
    }

    #[test]
    fn optional_inline_preview_still_displays_the_bundled_png() {
        let mut buf = Vec::new();
        let caps = Capabilities { terminal: true, columns: Some(48), allow_color: true };
        write_art(Mode::Image, caps, &mut buf).unwrap();
        let output = String::from_utf8(buf).unwrap();
        assert!(output.starts_with("\x1b]1337;File=inline=1;width=28;"));
        let encoded = output.split_once(':').unwrap().1.split_once('\x07').unwrap().0;
        assert!(LOGO_PNG.starts_with(b"\x89PNG\r\n\x1a\n"));
        assert_eq!(STANDARD.decode(encoded).unwrap(), LOGO_PNG);
    }
}
