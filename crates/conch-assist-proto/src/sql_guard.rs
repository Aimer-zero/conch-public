//! Strict read-only SQL lexer, validator, and automatic LIMIT injector.
//!
//! Ensures only single-statement read-only queries (`SELECT`, `EXPLAIN`, `SHOW`,
//! `DESCRIBE`, `DESC`) execute against configured databases, blocking mutations,
//! DDL, file exfiltration, timing DoS (`SLEEP`/`BENCHMARK`/`PG_SLEEP`), and
//! MySQL executable comment bypasses (`/*!50000 ...*/`).

/// Default row cap automatically appended to top-level `SELECT` statements lacking `LIMIT`.
pub const DEFAULT_SQL_MAX_ROWS: usize = 200;

/// Hard upper bound for automatic `LIMIT` injection.
pub const HARD_SQL_MAX_ROWS: usize = 1000;

const ALLOWED_LEADING_KEYWORDS: &[&str] = &["SELECT", "EXPLAIN", "SHOW", "DESCRIBE", "DESC"];

const FORBIDDEN_KEYWORDS: &[&str] = &[
    "INSERT",
    "UPDATE",
    "DELETE",
    "DROP",
    "ALTER",
    "TRUNCATE",
    "CREATE",
    "GRANT",
    "REVOKE",
    "FLUSH",
    "SHUTDOWN",
    "CALL",
    "EXEC",
    "EXECUTE",
    "COPY",
    "LOAD_FILE",
    "PG_READ_FILE",
    "PG_READ_BINARY_FILE",
    "PG_LS_DIR",
    "PG_STAT_FILE",
    "LO_IMPORT",
    "LO_EXPORT",
    "SLEEP",
    "BENCHMARK",
    "PG_SLEEP",
    "PG_SLEEP_FOR",
    "PG_SLEEP_UNTIL",
    "MERGE",
    "VACUUM",
    "REINDEX",
    "ATTACH",
    "DETACH",
    "PRAGMA",
    "PREPARE",
    "DEALLOCATE",
];

const FORBIDDEN_PAIRS: &[(&str, &str)] = &[
    ("INTO", "OUTFILE"),
    ("INTO", "DUMPFILE"),
    ("LOCK", "TABLES"),
    ("SET", "GLOBAL"),
    ("SET", "PERSIST"),
    ("LOAD", "DATA"),
    ("LOAD", "XML"),
    ("FOR", "UPDATE"),
];

#[derive(Debug)]
struct WordToken {
    upper: String,
    paren_depth: usize,
}

/// Validate that `sql` is a strictly read-only single statement and return a
/// normalized SQL string (comments stripped, trailing `;` trimmed, and `LIMIT`
/// appended for top-level `SELECT` queries without a top-level `LIMIT`).
pub fn validate_and_normalize_readonly_sql(sql: &str, max_rows: usize) -> Result<String, String> {
    if sql.contains('\0') {
        return Err("SQL query contains NUL byte".to_string());
    }
    let bytes = sql.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut cleaned = String::with_capacity(len + 16);
    let mut words: Vec<WordToken> = Vec::new();
    let mut paren_depth: usize = 0;
    let mut saw_semicolon = false;

    while i < len {
        let b = bytes[i];

        // Single-quoted string literal ('...' with '' and \' escapes)
        if b == b'\'' {
            if saw_semicolon {
                return Err("multi-statement SQL is forbidden".to_string());
            }
            cleaned.push('\'');
            i += 1;
            let mut closed = false;
            while i < len {
                let ch = bytes[i];
                if ch == b'\\' && i + 1 < len {
                    cleaned.push('\\');
                    cleaned.push(bytes[i + 1] as char);
                    i += 2;
                    continue;
                }
                if ch == b'\'' {
                    cleaned.push('\'');
                    i += 1;
                    if i < len && bytes[i] == b'\'' {
                        // SQL escaped quote ''
                        cleaned.push('\'');
                        i += 1;
                        continue;
                    }
                    closed = true;
                    break;
                }
                let c = sql[i..].chars().next().unwrap();
                cleaned.push(c);
                i += c.len_utf8();
            }
            if !closed {
                return Err("unterminated single-quoted SQL string literal".to_string());
            }
            continue;
        }

        // Double-quoted identifier ("...") or backtick identifier (`...`)
        if b == b'"' || b == b'`' {
            if saw_semicolon {
                return Err("multi-statement SQL is forbidden".to_string());
            }
            let quote = b;
            cleaned.push(quote as char);
            i += 1;
            let mut closed = false;
            while i < len {
                let ch = bytes[i];
                if ch == quote {
                    cleaned.push(quote as char);
                    i += 1;
                    if i < len && bytes[i] == quote {
                        cleaned.push(quote as char);
                        i += 1;
                        continue;
                    }
                    closed = true;
                    break;
                }
                let c = sql[i..].chars().next().unwrap();
                cleaned.push(c);
                i += c.len_utf8();
            }
            if !closed {
                return Err("unterminated quoted SQL identifier".to_string());
            }
            continue;
        }

        // Line comment: `-- ...`
        if b == b'-' && i + 1 < len && bytes[i + 1] == b'-' {
            i += 2;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            if !cleaned.ends_with(' ') && !cleaned.is_empty() {
                cleaned.push(' ');
            }
            continue;
        }

        // Block comment: `/* ... */` — reject executable MySQL hints `/*!...*/` and `/*+...*/`
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            if i + 2 < len && bytes[i + 2] == b'!' {
                return Err(
                    "MySQL executable comment hints (/*! ... */) are forbidden".to_string()
                );
            }
            i += 2;
            let mut closed = false;
            while i + 1 < len {
                if bytes[i] == b'*' && bytes[i + 1] == b'/' {
                    i += 2;
                    closed = true;
                    break;
                }
                i += 1;
            }
            if !closed {
                return Err("unterminated SQL block comment".to_string());
            }
            if !cleaned.ends_with(' ') && !cleaned.is_empty() {
                cleaned.push(' ');
            }
            continue;
        }

        // Reject Postgres dollar-quoted strings (`$$...$$` or `$tag$...$tag$`) outside literals.
        if b == b'$' {
            let mut j = i + 1;
            while j < len && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_') {
                j += 1;
            }
            if j < len && bytes[j] == b'$' {
                return Err("dollar-quoted SQL blocks ($$...$$) are forbidden".to_string());
            }
        }

        // Semicolon handling: only a single trailing semicolon is allowed.
        if b == b';' {
            if saw_semicolon {
                return Err("multi-statement SQL is forbidden".to_string());
            }
            saw_semicolon = true;
            i += 1;
            continue;
        }

        if b.is_ascii_whitespace() {
            if !cleaned.ends_with(' ') && !cleaned.is_empty() {
                cleaned.push(' ');
            }
            i += 1;
            continue;
        }

        if saw_semicolon {
            return Err("multi-statement SQL is forbidden".to_string());
        }

        if b == b'(' {
            paren_depth += 1;
            cleaned.push('(');
            i += 1;
            continue;
        }
        if b == b')' {
            if paren_depth == 0 {
                return Err("unbalanced closing parenthesis in SQL".to_string());
            }
            paren_depth -= 1;
            cleaned.push(')');
            i += 1;
            continue;
        }

        // Identifier / keyword token
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            i += 1;
            while i < len
                && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'$')
            {
                i += 1;
            }
            let raw_word = &sql[start..i];
            cleaned.push_str(raw_word);
            words.push(WordToken {
                upper: raw_word.to_ascii_uppercase(),
                paren_depth,
            });
            continue;
        }

        let c = sql[i..].chars().next().unwrap();
        cleaned.push(c);
        i += c.len_utf8();
    }

    if paren_depth != 0 {
        return Err("unbalanced opening parenthesis in SQL".to_string());
    }

    let trimmed = cleaned.trim();
    if trimmed.is_empty() || words.is_empty() {
        return Err("SQL query is empty".to_string());
    }

    let first = words[0].upper.as_str();
    if !ALLOWED_LEADING_KEYWORDS.contains(&first) {
        return Err(format!(
            "SQL statement must start with one of SELECT/EXPLAIN/SHOW/DESCRIBE/DESC (got {first})"
        ));
    }

    for w in &words {
        if FORBIDDEN_KEYWORDS.contains(&w.upper.as_str()) {
            return Err(format!("forbidden SQL keyword/function: {}", w.upper));
        }
    }

    for pair in words.windows(2) {
        let a = pair[0].upper.as_str();
        let b = pair[1].upper.as_str();
        if FORBIDDEN_PAIRS.iter().any(|&(fa, fb)| fa == a && fb == b) {
            return Err(format!("forbidden SQL clause: {a} {b}"));
        }
    }

    let mut normalized = trimmed.to_string();
    if first == "SELECT" {
        let has_top_level_limit = words
            .iter()
            .any(|w| w.paren_depth == 0 && w.upper == "LIMIT");
        if !has_top_level_limit {
            let limit = if max_rows == 0 {
                DEFAULT_SQL_MAX_ROWS
            } else {
                max_rows.min(HARD_SQL_MAX_ROWS)
            };
            normalized.push_str(&format!(" LIMIT {limit}"));
        }
    }

    Ok(normalized)
}
