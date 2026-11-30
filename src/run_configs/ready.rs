use alacritty_terminal::vte::{Parser, Perform};
use regex::Regex;

const MAX_LINE: usize = 4096;

pub(crate) struct Signal {
    pub url: Option<String>,
}

pub(crate) struct Matcher {
    pattern: Regex,
    line: String,
    overflow: bool,
    pub signal: Option<Signal>,
}

impl Matcher {
    pub fn new(pattern: Regex) -> Self {
        Self {
            pattern,
            line: String::new(),
            overflow: false,
            signal: None,
        }
    }

    pub fn feed(&mut self, parser: &mut Parser, bytes: &[u8]) -> Option<Signal> {
        parser.advance(self, bytes);
        self.signal.take()
    }
}

impl Perform for Matcher {
    fn print(&mut self, ch: char) {
        if self.signal.is_some() || self.overflow {
            return;
        }
        if self.line.len() + ch.len_utf8() <= MAX_LINE {
            self.line.push(ch);
        } else {
            self.overflow = true;
        }
    }

    fn execute(&mut self, byte: u8) {
        match byte {
            b'\t' => self.print('\t'),
            b'\r' | b'\n' => {
                if !self.overflow
                    && self.signal.is_none()
                    && let Some(captures) = self.pattern.captures(&self.line)
                {
                    let url = captures.get(1).and_then(|value| {
                        let value = value.as_str();
                        if let Ok(port) = value.parse::<u16>()
                            && port > 0
                        {
                            return Some(format!("http://localhost:{port}"));
                        }
                        let url = url::Url::parse(value).ok()?;
                        (matches!(url.scheme(), "http" | "https")
                            && url.has_host()
                            && url.username().is_empty()
                            && url.password().is_none())
                        .then(|| url.into())
                    });
                    self.signal = Some(Signal { url });
                }
                self.line.clear();
                self.overflow = false;
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ready_reads_complete_ansi_stripped_lines_and_discards_oversized_lines() {
        let mut matcher = Matcher::new(Regex::new(r"Local:\s+(\S+)").unwrap());
        let mut parser = Parser::new();
        assert!(
            matcher
                .feed(&mut parser, &vec![b'x'; MAX_LINE + 1])
                .is_none()
        );
        assert!(
            matcher
                .feed(
                    &mut parser,
                    b"Local: http://discarded.test\nLocal: \x1b[32mhttp://local"
                )
                .is_none()
        );
        let signal = matcher.feed(&mut parser, b"host:5173/\x1b[0m\r\n").unwrap();
        assert_eq!(signal.url.as_deref(), Some("http://localhost:5173/"));
        let signal = matcher
            .feed(&mut parser, b"Local: file:///secret\n")
            .unwrap();
        assert!(signal.url.is_none());
    }
}
