//! Event-driven Bastion / Auto-Login Expect engine for SSH, Telnet, and Serial sessions.
//!
//! Matches incoming PTY output (after ANSI CSI/OSC stripping) against ordered per-host rules
//! (`substring` or `regex`), enforces strict per-rule trigger caps to prevent loops, and tracks
//! masked secret payloads so auto-sent credentials never leak to session logs or diagnostics.

use regex::Regex;
use serde::{Deserialize, Serialize};

const MAX_RULES: usize = 16;
const MAX_BUFFER_CHARS: usize = 2048;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExpectRule {
    #[serde(default)]
    pub id: String,
    pub pattern: String,
    #[serde(default)]
    pub is_regex: bool,
    pub send: String,
    #[serde(default = "default_true")]
    pub append_newline: bool,
    #[serde(default)]
    pub mask_secret: bool,
    #[serde(default = "default_delay")]
    pub delay_ms: u64,
    #[serde(default = "default_one")]
    pub max_triggers: u32,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_true() -> bool {
    true
}
fn default_delay() -> u64 {
    200
}
fn default_one() -> u32 {
    1
}

#[derive(Debug, Clone)]
pub struct ExpectAction {
    pub rule_id: String,
    pub payload: Vec<u8>,
    pub delay_ms: u64,
    pub mask_secret: bool,
}

struct CompiledRule {
    rule: ExpectRule,
    regex: Option<Regex>,
    triggers: u32,
}

pub struct ExpectRunner {
    rules: Vec<CompiledRule>,
    window: String,
    ansi: crate::ansi::AnsiStripper,
    secrets_to_mask: Vec<String>,
}

/// Strip ANSI CSI/OSC/DCS escape sequences so prompts colored by JumpServer / bash / Cisco IOS
/// match reliably (delegated to shared `crate::ansi`).
pub fn strip_ansi_sequences(input: &str) -> String {
    crate::ansi::strip_ansi(input)
}

impl ExpectRunner {
    pub fn from_json(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        let parsed: Vec<ExpectRule> = serde_json::from_str(trimmed).ok()?;
        let mut rules = Vec::new();
        let mut secrets_to_mask = Vec::new();
        for mut r in parsed.into_iter().take(MAX_RULES) {
            if !r.enabled || r.pattern.trim().is_empty() || r.pattern.len() > 256 {
                continue;
            }
            if r.max_triggers == 0 {
                r.max_triggers = 1;
            }
            r.max_triggers = r.max_triggers.min(5);
            r.delay_ms = r.delay_ms.min(5000);
            let regex = if r.is_regex {
                Regex::new(&r.pattern).ok()
            } else {
                None
            };
            if r.is_regex && regex.is_none() {
                continue;
            }
            if r.mask_secret && !r.send.is_empty() {
                secrets_to_mask.push(r.send.clone());
            }
            rules.push(CompiledRule {
                rule: r,
                regex,
                triggers: 0,
            });
        }
        if rules.is_empty() {
            return None;
        }
        Some(Self {
            rules,
            window: String::new(),
            ansi: crate::ansi::AnsiStripper::new(),
            secrets_to_mask,
        })
    }

    pub fn is_exhausted(&self) -> bool {
        self.rules.iter().all(|r| r.triggers >= r.rule.max_triggers)
    }

    /// Feed a newly received PTY UTF-8 text chunk and return any matching auto-send actions.
    pub fn feed(&mut self, chunk: &str) -> Vec<ExpectAction> {
        if self.is_exhausted() || chunk.is_empty() {
            return Vec::new();
        }
        let clean = self.ansi.push(chunk);
        self.window.push_str(&clean);
        if self.window.len() > MAX_BUFFER_CHARS {
            let cut = self.window.len() - MAX_BUFFER_CHARS;
            let mut safe = cut;
            while safe < self.window.len() && !self.window.is_char_boundary(safe) {
                safe += 1;
            }
            self.window.drain(..safe);
        }

        let mut actions = Vec::new();
        for entry in &mut self.rules {
            if entry.triggers >= entry.rule.max_triggers {
                continue;
            }
            let matched = if let Some(re) = &entry.regex {
                re.is_match(&self.window)
            } else {
                self.window.contains(&entry.rule.pattern)
            };
            if matched {
                entry.triggers += 1;
                let mut payload = entry.rule.send.as_bytes().to_vec();
                if entry.rule.append_newline {
                    payload.push(b'\r');
                }
                actions.push(ExpectAction {
                    rule_id: entry.rule.id.clone(),
                    payload,
                    delay_ms: entry.rule.delay_ms,
                    mask_secret: entry.rule.mask_secret,
                });
                // Clear sliding window after match so the same prompt text doesn't double-fire.
                self.window.clear();
                break;
            }
        }
        actions
    }

    /// Redact any secret values marked `mask_secret: true` before writing output to logs.
    pub fn redact_secrets(&self, text: &str) -> String {
        if self.secrets_to_mask.is_empty() {
            return text.to_string();
        }
        let mut out = text.to_string();
        for s in &self.secrets_to_mask {
            if !s.is_empty() && out.contains(s.as_str()) {
                out = out.replace(s.as_str(), "[EXPECT_SECRET_REDACTED]");
            }
        }
        out
    }
}
