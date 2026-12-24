//! Redaction context at the left edge of an evicting log window. Only the unfinished
//! line and the state of an open multiline value need to survive eviction.
use super::{
    is_yaml_secret_section_header, looks_like_kube_secret, redact_sensitive, rules,
    SENSITIVE_KEY_ALT,
};
use regex::Regex;
use std::borrow::Cow;
use std::sync::OnceLock;

fn yaml_header(line: &str, kube_secret: bool) -> bool {
    rules().yaml_multiline_sensitive_key.is_match(line)
        || (kube_secret && is_yaml_secret_section_header(line.trim()))
}

fn quoted_key(line: &str) -> impl Iterator<Item = (u8, &str)> {
    static START: OnceLock<Regex> = OnceLock::new();
    START
        .get_or_init(|| {
            Regex::new(&format!(
                r#"(?i)["']?(?:{SENSITIVE_KEY_ALT})["']?\s*[:=]\s*["']"#
            ))
            .unwrap()
        })
        .find_iter(line)
        .map(|m| (line.as_bytes()[m.end() - 1], &line[m.end()..]))
}

#[derive(Default, Clone)]
enum Block {
    #[default]
    Plain,
    Pem,
    Indented(usize),
    Quoted(u8),
    JsonValue(usize),
    Json {
        depth: usize,
        quoted: bool,
        escaped: bool,
    },
}

impl Block {
    fn observe(&mut self, line: &str, kube_secret: bool, continuation: bool) -> bool {
        let trimmed = line.trim_start();
        match self {
            Self::Pem => {
                if line.contains("-----END ") && line.contains("PRIVATE KEY") {
                    *self = Self::Plain;
                }
                return true;
            }
            Self::Indented(indent)
                if continuation || trimmed.is_empty() || line.len() - trimmed.len() > *indent =>
            {
                return true
            }
            Self::Quoted(quote) => {
                if ends_quote(line.as_bytes(), *quote) {
                    *self = Self::Plain;
                }
                return true;
            }
            Self::JsonValue(_) if trimmed.is_empty() || trimmed.trim() == ":" => return true,
            Self::JsonValue(_)
                if trimmed
                    .trim_start_matches(':')
                    .trim_start()
                    .starts_with('{') =>
            {
                let rest = trimmed.trim_start_matches(':').trim_start();
                *self = Self::Json {
                    depth: 1,
                    quoted: false,
                    escaped: false,
                };
                self.advance_json(&rest.as_bytes()[1..]);
                return true;
            }
            Self::JsonValue(indent) if line.len() - trimmed.len() > *indent => {
                *self = Self::Indented(*indent);
                return true;
            }
            Self::Json { .. } => {
                self.advance_json(line.as_bytes());
                return true;
            }
            _ => *self = Self::Plain,
        }

        if let Some((_, after)) = line.rsplit_once("-----BEGIN ") {
            if after.contains("PRIVATE KEY") {
                if !after.contains("-----END ") {
                    *self = Self::Pem;
                }
                return true;
            }
        }
        let last_key = trimmed.trim_end().trim_end_matches(':').trim_end();
        if kube_secret && (last_key.ends_with("\"data\"") || last_key.ends_with("\"stringData\"")) {
            *self = Self::JsonValue(line.len() - trimmed.len());
            return true;
        }
        if line.contains(':') && yaml_header(line, kube_secret) {
            *self = Self::Indented(line.len() - trimmed.len());
            return true;
        }
        if kube_secret && (line.contains("\"data\"") || line.contains("\"stringData\"")) {
            static DATA: OnceLock<Regex> = OnceLock::new();
            let re = DATA
                .get_or_init(|| regex::Regex::new(r#""(?:data|stringData)"\s*:\s*\{"#).unwrap());
            if let Some(open) = re.find(line) {
                *self = Self::Json {
                    depth: 1,
                    quoted: false,
                    escaped: false,
                };
                self.advance_json(&line.as_bytes()[open.end()..]);
                return true;
            }
        }
        if line.contains(['"', '\'']) {
            for (quote, rest) in quoted_key(line) {
                if !ends_quote(rest.as_bytes(), quote) {
                    *self = Self::Quoted(quote);
                    return true;
                }
            }
        }
        false
    }

    fn advance_json(&mut self, text: &[u8]) {
        let Self::Json {
            depth,
            quoted,
            escaped,
        } = self
        else {
            return;
        };
        for &b in text {
            if *quoted {
                if *escaped {
                    *escaped = false;
                } else if b == b'\\' {
                    *escaped = true;
                } else if b == b'"' {
                    *quoted = false;
                }
            } else {
                match b {
                    b'"' => *quoted = true,
                    b'{' => *depth += 1,
                    b'}' => {
                        *depth -= 1;
                        if *depth == 0 {
                            *self = Self::Plain;
                            return;
                        }
                    }
                    _ => {}
                }
            }
        }
    }
}

fn ends_quote(text: &[u8], quote: u8) -> bool {
    let mut escaped = false;
    for &byte in text {
        if escaped {
            escaped = false;
        } else if byte == b'\\' {
            escaped = true;
        } else if byte == quote {
            return true;
        }
    }
    false
}

#[derive(Default, Clone)]
pub(crate) struct LogBoundary {
    block: Block,
    partial: Vec<u8>,
    sensitive_partial: bool,
    continuation: bool,
    kube_secret: bool,
}

impl LogBoundary {
    pub(crate) fn note_format(&mut self, bytes: &[u8]) {
        if !self.kube_secret {
            self.kube_secret = looks_like_kube_secret(&String::from_utf8_lossy(bytes));
        }
    }

    pub(crate) fn consume(&mut self, mut bytes: &[u8]) {
        // Keep parsing giant lines without retaining their contents. Keep the last
        // segment for separators split across writes and hide that partial line.
        const CHUNK: usize = 4096;
        static CREDENTIAL: std::sync::OnceLock<regex::bytes::Regex> = std::sync::OnceLock::new();
        let credential = CREDENTIAL.get_or_init(|| regex::bytes::Regex::new(
            r"(?i)pass|pwd|secret|key|auth|bearer|token|cert|://|-----|AKIA|ASIA|K10|eyJ|sk-|gh[pousr]_|github_pat_|glpat-|xox[baprs]-"
        ).unwrap());
        while !bytes.is_empty() {
            let count = bytes.len().min(CHUNK * 2 - self.partial.len());
            let search = &bytes[..count];
            let nl = search.iter().position(|&b| b == b'\n');
            let n = nl.unwrap_or(count);
            self.partial.extend_from_slice(&search[..n]);
            if nl.is_some() {
                let line = String::from_utf8_lossy(&self.partial);
                self.kube_secret |= looks_like_kube_secret(&line);
                self.block
                    .observe(&line, self.kube_secret, self.continuation);
                self.partial.clear();
                self.sensitive_partial = false;
                self.continuation = false;
                bytes = &bytes[n + 1..];
            } else {
                if self.partial.len() == CHUNK * 2 {
                    // Choose a cut between tokens when available.
                    let cut = self.partial[CHUNK..]
                        .iter()
                        .position(|&b| b.is_ascii_whitespace())
                        .map_or(CHUNK, |i| CHUNK + i + 1);
                    // Include lookahead so a credential prefix split at the cut is recognized.
                    let sensitive_cut = credential.is_match(&self.partial[..(cut + 32).min(self.partial.len())]);
                    let part = String::from_utf8_lossy(&self.partial[..cut]);
                    self.kube_secret |= looks_like_kube_secret(&part);
                    self.block
                        .observe(&part, self.kube_secret, self.continuation);
                    self.continuation = true;
                    self.partial.drain(..cut);
                    self.sensitive_partial |= sensitive_cut;
                }
                bytes = &bytes[n..];
            }
        }
    }

    fn render(&self, raw: &[u8]) -> String {
        let mut block = self.block.clone();
        let mut text = String::new();
        let decoded = String::from_utf8_lossy(raw);
        let kube_secret = self.kube_secret || looks_like_kube_secret(&decoded);
        // Preserve normal redaction of subsequent documents if their kind is already outside the window.
        let header = if self.kube_secret {
            "kind: Secret\n"
        } else {
            ""
        };
        text.push_str(header);
        let mut first = true;
        for line in decoded.split_inclusive('\n') {
            let body = line.strip_suffix('\n').unwrap_or(line);
            let hidden = block.observe(body, kube_secret, first && self.continuation);
            if hidden || (first && self.sensitive_partial) {
                text.push_str("[REDACTED]");
                if line.ends_with('\n') {
                    text.push('\n');
                }
            } else {
                text.push_str(line);
            }
            first = false;
        }
        let redacted = redact_sensitive(&text);
        redacted
            .strip_prefix(header)
            .unwrap_or(&redacted)
            .to_owned()
    }

    pub(crate) fn redact_suffix(&self, raw: &[u8]) -> String {
        if raw.is_empty() {
            return String::new();
        }
        let bytes = if self.partial.is_empty() {
            Cow::Borrowed(raw)
        } else {
            Cow::Owned([self.partial.as_slice(), raw].concat())
        };
        let rendered = self.render(&bytes);
        if self.partial.is_empty() {
            return rendered;
        }
        // The redactor may replace a token spanning the requested cursor. Remove
        // only the rendered prefix common to both views, never cut through UTF-8.
        let prior = self.render(&self.partial);
        let skip: usize = prior
            .chars()
            .zip(rendered.chars())
            .take_while(|(a, b)| a == b)
            .map(|(c, _)| c.len_utf8())
            .sum();
        rendered[skip..].to_owned()
    }
}
