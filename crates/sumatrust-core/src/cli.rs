/// Launch configuration for Visual Studio VSIX embedded mode.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EmbedConfig {
    pub parent_hwnd: Option<isize>,
    pub bg: Option<String>,
    pub fg: Option<String>,
    pub accent: Option<String>,
    pub ipc_pipe: Option<String>,
}

impl EmbedConfig {
    pub fn is_embedded(&self) -> bool {
        self.parent_hwnd.is_some_and(|h| h != 0)
    }

    pub fn vs_theme_colors(&self) -> (&str, &str, &str) {
        (
            self.bg.as_deref().unwrap_or("#252526"),
            self.fg.as_deref().unwrap_or("#F1F1F1"),
            self.accent.as_deref().unwrap_or("#007ACC"),
        )
    }
}

/// Parses a decimal or `0x`-prefixed hexadecimal HWND value, rejecting zero or invalid strings.
pub fn parse_hwnd_value(raw: &str) -> Option<isize> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    let val = if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        isize::from_str_radix(hex, 16).ok()?
    } else {
        s.parse::<isize>().ok()?
    };
    if val != 0 {
        Some(val)
    } else {
        None
    }
}

/// Parsed command-line launch intent (supports --register, --unregister, and --embed VSIX args).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CommandLineArgs {
    pub file_path: Option<String>,
    /// All non-switch arguments (documents to open), in order.
    pub file_paths: Vec<String>,
    pub print: bool,
    pub new_window: bool,
    pub register: bool,
    pub unregister: bool,
    pub embed: EmbedConfig,
}

impl CommandLineArgs {
    pub fn parse<I, S>(args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let items: Vec<String> = args.into_iter().map(|s| s.as_ref().to_string()).collect();
        let mut out = Self::default();
        let mut i = 0;
        while i < items.len() {
            let s = items[i].as_str();
            let switch = s.trim_start_matches(['/', '-']).to_ascii_lowercase();
            let is_switch = s.starts_with('/') || s.starts_with("--");
            if is_switch && switch == "print" {
                out.print = true;
            } else if is_switch && switch == "newwindow" {
                out.new_window = true;
            } else if is_switch && switch == "register" {
                out.register = true;
            } else if is_switch && switch == "unregister" {
                out.unregister = true;
            } else if is_switch && switch == "embed" {
                if let Some(val) = items.get(i + 1) {
                    out.embed.parent_hwnd = parse_hwnd_value(val);
                    i += 1;
                }
            } else if is_switch && switch == "bg" {
                if let Some(val) = items.get(i + 1) {
                    out.embed.bg = Some(val.clone());
                    i += 1;
                }
            } else if is_switch && switch == "fg" {
                if let Some(val) = items.get(i + 1) {
                    out.embed.fg = Some(val.clone());
                    i += 1;
                }
            } else if is_switch && switch == "accent" {
                if let Some(val) = items.get(i + 1) {
                    out.embed.accent = Some(val.clone());
                    i += 1;
                }
            } else if is_switch && switch == "ipc" {
                if let Some(val) = items.get(i + 1) {
                    let trimmed = val.trim();
                    if !trimmed.is_empty() {
                        out.embed.ipc_pipe = Some(trimmed.to_string());
                    }
                    i += 1;
                }
            } else if !is_switch {
                out.file_paths.push(s.to_string());
                if out.file_path.is_none() {
                    out.file_path = Some(s.to_string());
                }
            }
            i += 1;
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_switches_and_file() {
        let a = CommandLineArgs::parse(["/PRINT", "C:\\book.pdf", "/newwindow"]);
        assert_eq!(a.file_path.as_deref(), Some("C:\\book.pdf"));
        assert!(a.print);
        assert!(a.new_window);
        assert!(!a.register);
        assert!(!a.embed.is_embedded());
    }

    #[test]
    fn parses_register_switch_only() {
        let a = CommandLineArgs::parse(["/register"]);
        assert!(a.register);
        assert!(a.file_path.is_none());
    }

    #[test]
    fn parses_dash_register_unregister_and_multiple_files() {
        let a = CommandLineArgs::parse(["--unregister"]);
        assert!(a.unregister);
        let b = CommandLineArgs::parse(["--register", "a.pdf", "b.epub"]);
        assert!(b.register);
        assert_eq!(b.file_paths, vec!["a.pdf".to_string(), "b.epub".to_string()]);
    }

    #[test]
    fn parses_embed_decimal_hex_theme_ipc_and_files() {
        let a = CommandLineArgs::parse([
            "--embed",
            "123456",
            "--bg",
            "#1E1E1E",
            "--fg",
            "#DCDCDC",
            "--accent",
            "#007ACC",
            "--ipc",
            "SumatRustPDFVsix.abc123",
            "C:\\docs\\manual.pdf",
        ]);
        assert!(a.embed.is_embedded());
        assert_eq!(a.embed.parent_hwnd, Some(123456));
        assert_eq!(a.embed.vs_theme_colors(), ("#1E1E1E", "#DCDCDC", "#007ACC"));
        assert_eq!(a.embed.ipc_pipe.as_deref(), Some("SumatRustPDFVsix.abc123"));
        assert_eq!(a.file_paths, vec!["C:\\docs\\manual.pdf".to_string()]);

        let hex = CommandLineArgs::parse(["--embed", "0x1E240"]);
        assert!(hex.embed.is_embedded());
        assert_eq!(hex.embed.parent_hwnd, Some(0x1E240));
        assert!(hex.file_paths.is_empty());

        let zero = CommandLineArgs::parse(["--embed", "0", "--ipc", "  "]);
        assert!(!zero.embed.is_embedded());
        assert_eq!(zero.embed.parent_hwnd, None);
        assert_eq!(zero.embed.ipc_pipe, None);
    }
}
