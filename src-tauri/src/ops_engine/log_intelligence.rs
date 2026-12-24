//! Smart log post-processing & context/stacktrace capture for `conch_search_logs`:
//! - Server-side POSIX AWK script capturing bounded `context_before`, `context_after`, and
//!   Java/Python/Go/Node.js multi-line stacktrace continuations in a single pass.
//! - Cross-sink duplicate collapsing (`deduplicate`), exception signature grouping (`group_by_exception`),
//!   benign `ERROR` noise detection (e.g. `ERROR 消息处理成功`) & relevance ranking (`sort_by="relevance"`).

use super::search_logs::SearchLogMatch;
use crate::agent_tools::{parse_docker_log_output, ParsedDockerLogOutput};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// POSIX AWK filter supporting bounded `CONCH_CTX_B`, `CONCH_CTX_A`, and `CONCH_STACK`
/// (Java/Python/Go/Node.js stacktrace continuation capture) while preserving the exact
/// `__CONCH_LOG_META__` header contract.
pub(crate) const DOCKER_LOG_CONTEXT_AWK: &str = r#"BEGIN{
  inc_n=ENVIRON["CONCH_INC_N"]+0; exc_n=ENVIRON["CONCH_EXC_N"]+0;
  any_m=ENVIRON["CONCH_INC_ANY"]+0; ci=ENVIRON["CONCH_CI"]+0;
  lim=ENVIRON["CONCH_TAIL"]+0; if(lim<1)lim=200;
  ctx_b=ENVIRON["CONCH_CTX_B"]+0; if(ctx_b<0)ctx_b=0; if(ctx_b>30)ctx_b=30;
  ctx_a=ENVIRON["CONCH_CTX_A"]+0; if(ctx_a<0)ctx_a=0; if(ctx_a>50)ctx_a=50;
  want_stack=ENVIRON["CONCH_STACK"]+0;
  for(i=0;i<inc_n;i++){v=ENVIRON["CONCH_INC_" i];inc[i]=ci?tolower(v):v}
  for(i=0;i<exc_n;i++){v=ENVIRON["CONCH_EXC_" i];exc[i]=ci?tolower(v):v}
  scanned=0; matched=0; first_ts=""; last_ts=""; first_read_ts=""; last_read_ts="";
  err_line=""; timeout_err=""; active=-1; after_left=0; stack_left=0;
  sep=sprintf("%c",30);
}
function is_stack_line(s, raw_has_ts, body){
  body=s;
  if(raw_has_ts){
    sub(/^[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9][T ][0-9][0-9]:[0-9][0-9]:[0-9][0-9](\.[0-9]+)?(Z|[+-][0-9][0-9]:?[0-9][0-9])? /,"",body);
  }
  if(body ~ /^[ \t]+at[ \t]+/) return 1;
  if(body ~ /^at[ \t]+[A-Za-z0-9_$.]+\(/) return 1;
  if(body ~ /^Caused by:/) return 1;
  if(body ~ /^[ \t]+\.\.\.[ \t]+[0-9]+[ \t]+(more|common frames omitted)/) return 1;
  if(body ~ /^Traceback \(most recent call last\):/) return 1;
  if(body ~ /^[ \t]+File ".*", line [0-9]+/) return 1;
  if(body ~ /^goroutine [0-9]+ \[/) return 1;
  if(body ~ /^panic:/) return 1;
  if(body ~ /^\t\/.*:[0-9]+/) return 1;
  if(body ~ /^[A-Za-z0-9_$.]+(Exception|Error|Throwable)(:|$)/) return 1;
  if(!raw_has_ts && body ~ /^[ \t]+[^ \t]/) return 1;
  return 0;
}
{
  line=$0;
  if(index(line,"__CONCH_TIMEOUT__\t")==1){timeout_err=substr(line,19);next}
  has_ts=match(line,/[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9][T ][0-9][0-9]:[0-9][0-9]:[0-9][0-9](\.[0-9]+)?(Z|[+-][0-9][0-9]:?[0-9][0-9])?/);
  ts=has_ts?substr(line,RSTART,RLENGTH):"";
  if(NR<=2&&!has_ts&&(index(line,"Error")==1||index(line,"Cannot connect to the Docker daemon")>0||index(line,"permission denied")>0||index(line,"Permission denied")>0||index(line,"insufficient permissions")>0||index(line,"no such service")>0||index(line,"No such container")>0)){
    if(err_line=="")err_line=line; next
  }
  scanned++;
  if(ts!=""){if(first_read_ts=="")first_read_ts=ts; last_read_ts=ts}
  hay=ci?tolower(line):line;
  ok=1;
  if(inc_n>0){
    if(any_m){ok=0;for(i=0;i<inc_n;i++){if(index(hay,inc[i])>0){ok=1;break}}}
    else{for(i=0;i<inc_n;i++){if(index(hay,inc[i])==0){ok=0;break}}}
  }
  if(ok&&exc_n>0){for(i=0;i<exc_n;i++){if(index(hay,exc[i])>0){ok=0;break}}}

  if(want_stack && active>=0 && stack_left>0 && is_stack_line(line, has_ts)){
    m_stack[active]=(m_stack[active]==""?line:m_stack[active] sep line);
    stack_left--;
    if(after_left<=0 && stack_left<=0){ active=-1 }
  } else if(ok){
    if(first_ts==""&&ts!="")first_ts=ts;
    if(ts!="")last_ts=ts;
    slot=matched%lim;
    m_line[slot]=line;
    m_before[slot]="";
    if(ctx_b>0){
      b_start=scanned-ctx_b; if(b_start<1)b_start=1;
      for(k=b_start;k<scanned;k++){
        if((k % ctx_b) in ring){
          m_before[slot]=(m_before[slot]==""?ring[k%ctx_b]:m_before[slot] sep ring[k%ctx_b]);
        }
      }
    }
    m_after[slot]="";
    m_stack[slot]="";
    active=slot;
    after_left=ctx_a;
    stack_left=want_stack?40:0;
    matched++;
  } else if(active>=0){
    stack_left=0;
    if(after_left>0){
      m_after[active]=(m_after[active]==""?line:m_after[active] sep line);
      after_left--;
    }
    if(after_left<=0){
      active=-1;
    }
  }
  if(ctx_b>0){ ring[scanned%ctx_b]=line }
}
END{
  ret=matched<lim?matched:lim; trunc=matched>lim?1:0;
  printf "__CONCH_LOG_META__\t%d\t%d\t%d\t%s\t%s\t%d\t%s\t%s\n",matched,ret,trunc,first_ts,last_ts,scanned,first_read_ts,last_read_ts;
  if(timeout_err!=""){printf "__CONCH_DOCKER_ERR__\t%s\n",timeout_err}
  else if(err_line!=""&&matched==0){printf "__CONCH_DOCKER_ERR__\t%s\n",err_line}
  start=matched>lim?matched-lim:0;
  for(j=start;j<matched;j++){
    slot=j%lim;
    print "__CONCH_MATCH_START__";
    if(m_before[slot]!=""){
      nb=split(m_before[slot], ba, sep);
      for(bi=1;bi<=nb;bi++){printf "__CONCH_CTX_B__\t%s\n",ba[bi]}
    }
    printf "__CONCH_MATCH_LINE__\t%s\n",m_line[slot];
    if(m_after[slot]!=""){
      na=split(m_after[slot], aa, sep);
      for(ai=1;ai<=na;ai++){printf "__CONCH_CTX_A__\t%s\n",aa[ai]}
    }
    if(m_stack[slot]!=""){
      ns=split(m_stack[slot], sa, sep);
      for(si=1;si<=ns;si++){printf "__CONCH_STACK__\t%s\n",sa[si]}
    }
    print "__CONCH_MATCH_END__";
  }
}"#;

#[derive(Debug, Clone, Default)]
pub struct RichLogLine {
    pub line: String,
    pub context_before: Vec<String>,
    pub context_after: Vec<String>,
    pub stacktrace: Vec<String>,
}

/// Parse output produced by either [`DOCKER_LOG_CONTEXT_AWK`] or plain `DOCKER_LOG_FILTER_AWK`.
pub fn parse_rich_log_output(
    raw: &str,
    requested_tail: usize,
) -> (ParsedDockerLogOutput, Vec<RichLogLine>) {
    let parsed = parse_docker_log_output(raw, requested_tail);
    if !parsed.output.contains("__CONCH_MATCH_START__") {
        let lines = parsed
            .output
            .lines()
            .filter_map(|l| {
                let t = l.trim();
                if t.is_empty() {
                    None
                } else {
                    Some(RichLogLine {
                        line: t.to_string(),
                        ..Default::default()
                    })
                }
            })
            .collect();
        return (parsed, lines);
    }

    let mut out = Vec::new();
    let mut cur: Option<RichLogLine> = None;
    for raw_line in parsed.output.lines() {
        if raw_line == "__CONCH_MATCH_START__" {
            if let Some(item) = cur.take() {
                if !item.line.is_empty() {
                    out.push(item);
                }
            }
            cur = Some(RichLogLine::default());
            continue;
        }
        if raw_line == "__CONCH_MATCH_END__" {
            if let Some(item) = cur.take() {
                if !item.line.is_empty() {
                    out.push(item);
                }
            }
            continue;
        }
        if let Some(ref mut item) = cur {
            if let Some(b) = raw_line.strip_prefix("__CONCH_CTX_B__\t") {
                item.context_before.push(b.to_string());
            } else if let Some(m) = raw_line.strip_prefix("__CONCH_MATCH_LINE__\t") {
                item.line = m.trim().to_string();
            } else if let Some(a) = raw_line.strip_prefix("__CONCH_CTX_A__\t") {
                item.context_after.push(a.to_string());
            } else if let Some(s) = raw_line.strip_prefix("__CONCH_STACK__\t") {
                item.stacktrace.push(s.to_string());
            }
        }
    }
    if let Some(item) = cur.take() {
        if !item.line.is_empty() {
            out.push(item);
        }
    }
    (parsed, out)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExceptionGroup {
    pub signature: String,
    pub exception_type: String,
    pub count: usize,
    pub hosts: Vec<String>,
    pub services: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_seen: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_seen: Option<String>,
    pub relevance_score: i32,
    #[serde(default, skip_serializing_if = "is_false")]
    pub noise_flag: bool,
    pub sample_message: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sample_stacktrace: Vec<String>,
}

fn is_false(v: &bool) -> bool {
    !*v
}

#[derive(Debug, Clone, Default)]
pub struct LogIntelligenceOpts {
    pub deduplicate: bool,
    pub group_by_exception: bool,
    pub sort_by_relevance: bool,
}

#[derive(Debug, Clone, Default)]
pub struct LogIntelligenceOutput {
    pub matches: Vec<SearchLogMatch>,
    pub exception_groups: Vec<ExceptionGroup>,
    pub deduplicated_removed_count: usize,
    pub noise_demoted_count: usize,
}

/// Detect false-positive `ERROR` log noise such as `ERROR 消息处理成功` or `ERROR callback success`
/// that contains explicit benign completion phrasing and zero real failure/exception indicators.
pub fn is_benign_error_noise(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    let has_error_level = lower.contains(" error ")
        || lower.contains("[error]")
        || lower.contains("level=error")
        || lower.contains("\"level\":\"error\"")
        || lower.starts_with("error ");
    if !has_error_level {
        return false;
    }

    let real_error_tokens = [
        "exception",
        "throwable",
        "traceback",
        "panic:",
        "fatal",
        "deadlock",
        "oomkilled",
        "outofmemory",
        "timeout",
        "timed out",
        "econnrefused",
        "connection refused",
        "broken pipe",
        "reset by peer",
        "failed",
        "failure",
        "denied",
        "unauthorized",
        "forbidden",
        "502",
        "503",
        "504",
        "500 internal",
        "异常",
        "失败",
        "超时",
        "死锁",
        "拒绝",
        "报错",
        "中断",
        "错误码",
        "stacktrace",
    ];
    if real_error_tokens.iter().any(|t| lower.contains(t)) {
        return false;
    }

    let benign_tokens = [
        "消息处理成功",
        "处理成功",
        "执行成功",
        "消费成功",
        "推送成功",
        "回调成功",
        "请求成功",
        "发送成功",
        "更新成功",
        "同步成功",
        "completed successfully",
        "processed successfully",
        "handled successfully",
        "\"success\":true",
        "\"success\": true",
        "status=200",
        "status: 200",
        "code=200",
        "code=0",
        " ok ",
        " success",
    ];
    benign_tokens.iter().any(|t| lower.contains(t))
}

/// Extract a canonical exception / fault type from a log line and optional stacktrace lines.
pub fn extract_exception_type(message: &str, stacktrace: &[String]) -> String {
    // Scan message + stacktrace for standard Java/Python/JS Exception/Error class names.
    for text in std::iter::once(message).chain(stacktrace.iter().map(String::as_str)) {
        for raw_tok in text.split(|c: char| {
            c.is_whitespace() || matches!(c, ':' | '(' | ')' | '[' | ']' | ',' | '"' | '\'' | ';')
        }) {
            let tok = raw_tok.trim();
            if tok.len() >= 6
                && (tok.ends_with("Exception")
                    || tok.ends_with("Error")
                    || tok.ends_with("Throwable"))
                && tok
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '$'))
            {
                let short = tok.rsplit('.').next().unwrap_or(tok);
                if short.len() >= 5
                    && !matches!(
                        short,
                        "Error" | "ERROR" | "error" | "Exception" | "LogError"
                    )
                {
                    return short.to_string();
                }
            }
        }
    }

    let lower = message.to_ascii_lowercase();
    if lower.contains("deadlock") || message.contains("死锁") {
        return "DatabaseDeadlock".into();
    }
    if lower.contains("oomkilled") || lower.contains("outofmemory") {
        return "OutOfMemory".into();
    }
    if lower.contains("econnrefused") || lower.contains("connection refused") {
        return "ConnectionRefused".into();
    }
    if lower.contains("timed out") || lower.contains("timeout") || message.contains("超时") {
        return "Timeout".into();
    }
    if lower.contains("panic:") {
        return "GoPanic".into();
    }
    if lower.contains("traceback (most recent call last)") {
        return "PythonTraceback".into();
    }
    if lower.contains(" 502 ") || lower.contains("status=502") || lower.contains("502 bad gateway") {
        return "HTTP_502".into();
    }
    if lower.contains(" 503 ") || lower.contains("status=503") {
        return "HTTP_503".into();
    }
    if lower.contains(" 504 ") || lower.contains("status=504") {
        return "HTTP_504".into();
    }
    if is_benign_error_noise(message) {
        return "BenignErrorLogNoise".into();
    }
    "LogEvent".into()
}

/// Normalize a log line (and optional top stack frames) into a stable cross-sink deduplication signature.
/// Strips timestamps, thread IDs, logger class prefixes, UUIDs, hex addresses, IPs, and numeric IDs
/// so the same exception logged by two appenders collapses cleanly.
pub fn normalize_log_signature(message: &str, stacktrace: &[String]) -> (String, String) {
    let exc_type = extract_exception_type(message, stacktrace);
    let core = strip_log_envelope(message);
    let norm_msg = scrub_volatile_tokens(&core);

    // Include the top normalized stack frame when present so distinct entry sites stay separate
    // while truncated duplicate stacktraces from global AOP/catch-all loggers still collapse cleanly.
    let mut stack_key = String::new();
    for frame in stacktrace.iter().take(1) {
        let f = scrub_volatile_tokens(&strip_log_envelope(frame));
        if !f.is_empty() {
            stack_key.push_str(&f);
        }
    }

    let material = format!("{exc_type}|{norm_msg}|{stack_key}");
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in material.as_bytes() {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    (format!("sig-{hash:016x}"), exc_type)
}

fn strip_log_envelope(line: &str) -> String {
    let mut s = line.trim();
    // Strip leading RFC3339 / ISO timestamps (may appear twice: docker ts + app ts).
    for _ in 0..2 {
        let trimmed = s.trim_start();
        if trimmed.len() >= 19
            && trimmed.as_bytes()[0..4].iter().all(u8::is_ascii_digit)
            && trimmed.as_bytes()[4] == b'-'
            && trimmed.as_bytes()[7] == b'-'
            && (trimmed.as_bytes()[10] == b'T' || trimmed.as_bytes()[10] == b' ')
        {
            if let Some(pos) = trimmed.find(|c: char| c.is_whitespace()) {
                let after = trimmed[pos..].trim_start();
                // Handle `YYYY-MM-DD HH:MM:SS.mmm` where date & time were space-separated
                if after.len() >= 8
                    && after.as_bytes()[0..2].iter().all(u8::is_ascii_digit)
                    && after.as_bytes()[2] == b':'
                {
                    if let Some(pos2) = after.find(|c: char| c.is_whitespace()) {
                        s = after[pos2..].trim_start();
                        continue;
                    }
                }
                s = after;
                continue;
            }
        }
        break;
    }

    // Strip standard Java/Spring `[thread] LEVEL com.pkg.Class - ` or `LEVEL [thread] logger : ` prefixes
    // so the same message logged by two different loggers/appenders yields the exact same core body.
    if let Some(idx) = s.find(" - ") {
        if idx <= 140 {
            s = s[idx + 3..].trim_start();
        }
    } else if let Some(idx) = s.find(" : ") {
        if idx <= 140 {
            s = s[idx + 3..].trim_start();
        }
    }
    s.to_string()
}

fn scrub_volatile_tokens(input: &str) -> String {
    let mut out = String::with_capacity(input.len().min(200));
    let mut prev_space = false;
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch.is_whitespace() {
            if !prev_space && !out.is_empty() {
                out.push(' ');
                prev_space = true;
            }
            continue;
        }
        // Replace numeric/hex sequences & UUID chunks
        if ch.is_ascii_digit() {
            while let Some(&n) = chars.peek() {
                if n.is_ascii_hexdigit() || matches!(n, '.' | '-' | ':' | 'x' | 'X') {
                    chars.next();
                } else {
                    break;
                }
            }
            out.push('#');
            prev_space = false;
            continue;
        }
        out.push(ch.to_ascii_lowercase());
        prev_space = false;
        if out.len() >= 180 {
            break;
        }
    }
    out.trim().to_string()
}

pub fn score_match_relevance(
    message: &str,
    stacktrace: &[String],
    exception_type: &str,
    noise_flag: bool,
    query_terms: &[String],
) -> i32 {
    if noise_flag {
        return -80;
    }
    let mut score = 20;
    let lower = message.to_ascii_lowercase();

    if matches!(
        exception_type,
        "DatabaseDeadlock" | "OutOfMemory" | "GoPanic" | "ConnectionRefused"
    ) || exception_type.ends_with("Exception")
        || exception_type.ends_with("Error")
    {
        score += 45;
    }
    if !stacktrace.is_empty() {
        score += 20;
    }
    if lower.contains("fatal") || lower.contains("panic") || lower.contains("deadlock") {
        score += 30;
    } else if lower.contains("error") || lower.contains("exception") || lower.contains("failed") {
        score += 15;
    } else if lower.contains("warn") || lower.contains("timeout") {
        score += 8;
    }

    for term in query_terms {
        let tl = term.to_ascii_lowercase();
        if !tl.is_empty() && lower.contains(&tl) {
            score += 10;
        }
    }
    score
}

/// Apply deduplication, exception grouping, benign ERROR noise demotion, and relevance sorting.
pub fn apply_log_intelligence(
    mut matches: Vec<SearchLogMatch>,
    opts: &LogIntelligenceOpts,
    query_terms: &[String],
) -> LogIntelligenceOutput {
    let mut noise_demoted_count = 0usize;
    let mut groups: BTreeMap<String, ExceptionGroup> = BTreeMap::new();
    let mut group_hosts: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut group_services: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();

    // Annotated tuple: (signature, match)
    let mut annotated: Vec<(String, SearchLogMatch)> = Vec::with_capacity(matches.len());

    for mut m in matches.drain(..) {
        let noise = is_benign_error_noise(&m.message);
        if noise {
            noise_demoted_count += 1;
        }
        let (sig, exc_type) = normalize_log_signature(&m.message, &m.stacktrace);
        let score = score_match_relevance(&m.message, &m.stacktrace, &exc_type, noise, query_terms);

        m.noise_flag = noise;
        if opts.sort_by_relevance || opts.group_by_exception || opts.deduplicate {
            m.relevance_score = Some(score);
            if exc_type != "LogEvent" {
                m.exception_type = Some(exc_type.clone());
            }
        }

        if opts.group_by_exception || opts.deduplicate {
            group_hosts
                .entry(sig.clone())
                .or_default()
                .insert(m.host.clone());
            group_services
                .entry(sig.clone())
                .or_default()
                .insert(m.service.clone());
            let entry = groups.entry(sig.clone()).or_insert_with(|| ExceptionGroup {
                signature: sig.clone(),
                exception_type: exc_type.clone(),
                count: 0,
                hosts: Vec::new(),
                services: Vec::new(),
                first_seen: m.timestamp.clone(),
                last_seen: m.timestamp.clone(),
                relevance_score: score,
                noise_flag: noise,
                sample_message: m.message.clone(),
                sample_stacktrace: m.stacktrace.clone(),
            });
            entry.count += 1;
            if let Some(ref ts) = m.timestamp {
                if entry.first_seen.as_deref().is_none_or(|f| ts.as_str() < f) {
                    entry.first_seen = Some(ts.clone());
                }
                if entry.last_seen.as_deref().is_none_or(|l| ts.as_str() > l) {
                    entry.last_seen = Some(ts.clone());
                }
            }
            if m.stacktrace.len() > entry.sample_stacktrace.len() {
                entry.sample_stacktrace = m.stacktrace.clone();
            }
        }

        annotated.push((sig, m));
    }

    // Deduplicate when requested: collapse matches sharing (host, service, signature),
    // retaining the richest sample (preferring one with stacktrace/context) and recording duplicate_count.
    let mut deduplicated_removed_count = 0usize;
    let mut final_matches: Vec<SearchLogMatch> = if opts.deduplicate {
        let mut by_key: BTreeMap<(String, String, String), SearchLogMatch> = BTreeMap::new();
        for (sig, m) in annotated {
            let key = (m.host.clone(), m.service.clone(), sig);
            match by_key.get_mut(&key) {
                Some(existing) => {
                    let prev = existing.duplicate_count.unwrap_or(1);
                    existing.duplicate_count = Some(prev + 1);
                    deduplicated_removed_count += 1;
                    // Upgrade retained evidence if the duplicate carries a richer stacktrace or context
                    if m.stacktrace.len() > existing.stacktrace.len() {
                        existing.stacktrace = m.stacktrace;
                    }
                    if m.context_before.len() > existing.context_before.len() {
                        existing.context_before = m.context_before;
                    }
                    if m.context_after.len() > existing.context_after.len() {
                        existing.context_after = m.context_after;
                    }
                }
                None => {
                    by_key.insert(key, m);
                }
            }
        }
        by_key.into_values().collect()
    } else {
        annotated.into_iter().map(|(_, m)| m).collect()
    };

    if opts.sort_by_relevance {
        final_matches.sort_by(|a, b| {
            b.relevance_score
                .unwrap_or(0)
                .cmp(&a.relevance_score.unwrap_or(0))
                .then_with(|| {
                    b.duplicate_count
                        .unwrap_or(1)
                        .cmp(&a.duplicate_count.unwrap_or(1))
                })
                .then_with(|| b.stacktrace.len().cmp(&a.stacktrace.len()))
                .then_with(|| {
                    b.timestamp
                        .as_deref()
                        .unwrap_or("")
                        .cmp(a.timestamp.as_deref().unwrap_or(""))
                })
        });
    } else {
        final_matches.sort_by(|a, b| {
            a.timestamp
                .as_deref()
                .unwrap_or("")
                .cmp(b.timestamp.as_deref().unwrap_or(""))
                .then(a.host.cmp(&b.host))
                .then(a.service.cmp(&b.service))
        });
    }

    let mut exception_groups: Vec<ExceptionGroup> = groups
        .into_values()
        .map(|mut g| {
            if let Some(hs) = group_hosts.remove(&g.signature) {
                g.hosts = hs.into_iter().collect();
            }
            if let Some(ss) = group_services.remove(&g.signature) {
                g.services = ss.into_iter().collect();
            }
            g
        })
        .collect();
    exception_groups.sort_by(|a, b| {
        b.relevance_score
            .cmp(&a.relevance_score)
            .then_with(|| b.count.cmp(&a.count))
    });
    exception_groups.truncate(50);

    LogIntelligenceOutput {
        matches: final_matches,
        exception_groups,
        deduplicated_removed_count,
        noise_demoted_count,
    }
}
