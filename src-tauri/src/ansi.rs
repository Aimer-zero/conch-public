//! Shared streaming ANSI escape-sequence stripper (CSI, OSC, DCS/APC/PM, 2-byte ESC).
//! Handles escape sequences split across arbitrary PTY/TCP read chunk boundaries so
//! Expect prompt matchers, bastion output extractors, and printable session logs never
//! see broken escape fragments.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum State {
    #[default]
    Normal,
    Esc,
    Csi,
    Osc,
    OscEsc,
    StringSeq,
    StringEsc,
}

#[derive(Debug, Clone, Default)]
pub struct AnsiStripper {
    state: State,
}

impl AnsiStripper {
    pub fn new() -> Self {
        Self {
            state: State::Normal,
        }
    }

    /// Feed a UTF-8 chunk and return the printable text with ANSI escape sequences removed.
    pub fn push(&mut self, input: &str) -> String {
        let mut out = String::with_capacity(input.len());
        for ch in input.chars() {
            match self.state {
                State::Normal => {
                    if ch == '\x1b' {
                        self.state = State::Esc;
                    } else {
                        out.push(ch);
                    }
                }
                State::Esc => match ch {
                    '[' => self.state = State::Csi,
                    ']' => self.state = State::Osc,
                    'P' | '_' | '^' => self.state = State::StringSeq, // DCS / APC / PM
                    _ => self.state = State::Normal,
                },
                State::Csi => {
                    if ('@'..='~').contains(&ch) {
                        self.state = State::Normal;
                    }
                }
                State::Osc => {
                    if ch == '\x07' {
                        self.state = State::Normal;
                    } else if ch == '\x1b' {
                        self.state = State::OscEsc;
                    }
                }
                State::OscEsc => {
                    if ch == '\\' {
                        self.state = State::Normal;
                    } else if ch != '\x1b' {
                        self.state = State::Osc;
                    }
                }
                State::StringSeq => {
                    if ch == '\x1b' {
                        self.state = State::StringEsc;
                    }
                }
                State::StringEsc => {
                    if ch == '\\' {
                        self.state = State::Normal;
                    } else if ch != '\x1b' {
                        self.state = State::StringSeq;
                    }
                }
            }
        }
        out
    }

    pub fn reset(&mut self) {
        self.state = State::Normal;
    }
}

/// Stateless helper to strip ANSI sequences from a complete string.
pub fn strip_ansi(input: &str) -> String {
    let mut stripper = AnsiStripper::new();
    stripper.push(input)
}
