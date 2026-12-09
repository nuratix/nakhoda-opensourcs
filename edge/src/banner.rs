use std::io::{self, IsTerminal, Write};

pub(crate) const PRODUCT: &str = "Nakhoda Edge by Nuratix";
pub(crate) const DOCS: &str = "https://www.nuratix.com/nakhoda/docs/";
const PROJECT: &str = "https://www.nuratix.com/nakhoda/";
const SUPPORT: &str = "https://www.nuratix.com/support/";
const ART: &str = include_str!("../assets/nakhoda-terminal.txt");

#[derive(Debug, PartialEq, Eq)]
enum StartupBanner {
    Compact,
    Full,
    Hidden,
}

fn startup_banner(terminal: bool, preference: Option<&str>) -> StartupBanner {
    match preference {
        Some("off") => StartupBanner::Hidden,
        Some("full") if terminal => StartupBanner::Full,
        _ if terminal => StartupBanner::Compact,
        _ => StartupBanner::Hidden,
    }
}

pub(crate) fn show_startup() {
    let stderr = io::stderr();
    match startup_banner(
        stderr.is_terminal(),
        std::env::var("NAKHODA_BANNER").ok().as_deref(),
    ) {
        StartupBanner::Hidden => {}
        StartupBanner::Compact => {
            let mut terminal = stderr.lock();
            let _ = writeln!(terminal, "       [] []");
            let _ = writeln!(terminal, "     __[][]__");
            let _ = writeln!(terminal, "     \\_____/  {PRODUCT} v{}", env!("CARGO_PKG_VERSION"));
            let _ = writeln!(terminal, "              Docs: {DOCS}");
        }
        StartupBanner::Full => {
            let _ = write_full(&mut stderr.lock());
        }
    }
}

pub(crate) fn write_full(out: &mut impl Write) -> io::Result<()> {
    for line in ART.lines() {
        writeln!(out, "{}", line.trim_end())?;
    }
    writeln!(out, "\n{PRODUCT} v{}", env!("CARGO_PKG_VERSION"))?;
    writeln!(out, "Project: {PROJECT}")?;
    writeln!(out, "Docs:    {DOCS}")?;
    writeln!(out, "Support: {SUPPORT}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn service_logs_stay_compact_even_if_full_art_was_requested() {
        assert_eq!(startup_banner(false, None), StartupBanner::Hidden);
        assert_eq!(startup_banner(false, Some("full")), StartupBanner::Hidden);
        assert_eq!(startup_banner(true, Some("off")), StartupBanner::Hidden);
        assert_eq!(startup_banner(true, None), StartupBanner::Compact);
        assert_eq!(startup_banner(true, Some("full")), StartupBanner::Full);
    }

    #[test]
    fn standalone_banner_contains_supplied_art_and_official_resources() {
        let mut bytes = Vec::new();
        write_full(&mut bytes).unwrap();
        let output = String::from_utf8(bytes).unwrap();
        assert!(output.contains("▓▓▓▓▓"));
        assert!(output.contains(PRODUCT));
        assert!(output.contains(DOCS));
        assert!(output.contains(SUPPORT));
        assert!(output.lines().all(|line| line == line.trim_end()));
    }
}
