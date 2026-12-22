/// Parsed command-line launch intent (matches SumatraloniaPDF).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CommandLineArgs {
    pub file_path: Option<String>,
    pub print: bool,
    pub new_window: bool,
    pub register: bool,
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
            if s.eq_ignore_ascii_case("/print") {
                out.print = true;
            } else if s.eq_ignore_ascii_case("/newwindow") {
                out.new_window = true;
            } else if s.eq_ignore_ascii_case("/register") {
                out.register = true;
            } else if !s.starts_with('/') && out.file_path.is_none() {
                out.file_path = Some(s.to_string());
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
}
