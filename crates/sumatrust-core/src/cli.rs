/// Parsed command-line launch intent (matches SumatraloniaPDF, plus --register/--unregister).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CommandLineArgs {
    pub file_path: Option<String>,
    /// All non-switch arguments (documents to open), in order.
    pub file_paths: Vec<String>,
    pub print: bool,
    pub new_window: bool,
    pub register: bool,
    pub unregister: bool,
}

impl CommandLineArgs {
    pub fn parse<I, S>(args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut out = Self::default();
        for arg in args {
            let s = arg.as_ref();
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
            } else if !is_switch {
                out.file_paths.push(s.to_string());
                if out.file_path.is_none() {
                    out.file_path = Some(s.to_string());
                }
            }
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
}
