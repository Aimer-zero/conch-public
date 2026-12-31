use super::{checks::decode, command, select, Resource, MAX_RESOURCES};
use conch_assist_proto::ToolSpec;
use serde::Deserialize;
use serde_json::{json, Value};

pub(super) const READ: &str = "probe_shared_exec_readonly";
pub(super) const JOB: &str = "probe_shared_exec_job";
pub(super) const PROPOSE: &str = conch_probe::SHARED_PROPOSAL;
const INVALID: &str = "Invalid SSH diagnostic parameters / SSH 诊断参数无效";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Read {
    pub targets: Vec<String>,
    pub command: String,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Request {
    Start {
        targets: Vec<String>,
        command: String,
        #[serde(default = "default_samples")]
        samples: u32,
        #[serde(default = "default_interval")]
        interval_secs: u64,
    },
    Status {
        job_id: u64,
        #[serde(default)]
        after_seq: usize,
    },
    Cancel {
        job_id: u64,
    },
}

fn default_samples() -> u32 {
    6
}
fn default_interval() -> u64 {
    5
}

fn validate_start(targets: &[String], command: &str) -> Result<(), String> {
    if targets.is_empty() || targets.len() > MAX_RESOURCES {
        return Err(INVALID.into());
    }
    for (index, alias) in targets.iter().enumerate() {
        let valid = alias
            .strip_prefix("ssh-")
            .and_then(|n| n.parse::<usize>().ok())
            .is_some_and(|n| n > 0 && alias == &format!("ssh-{n}"));
        if !valid || targets[..index].contains(alias) {
            return Err(INVALID.into());
        }
    }
    command::validate(command)
}

impl Read {
    pub fn parse(args: &Value) -> Result<Self, String> {
        let input: Self = decode(args)?;
        validate_start(&input.targets, &input.command)?;
        Ok(input)
    }
}

impl Request {
    pub fn parse(args: &Value) -> Result<Self, String> {
        let input: Self = decode(args)?;
        match &input {
            Self::Start {
                targets,
                command,
                samples,
                interval_secs,
            } => {
                if !(1..=120).contains(samples) || !(2..=60).contains(interval_secs) {
                    return Err(INVALID.into());
                }
                validate_start(targets, command)?;
            }
            Self::Status { job_id, .. } | Self::Cancel { job_id } if *job_id == 0 => {
                return Err(INVALID.into())
            }
            _ => {}
        }
        Ok(input)
    }
}

// 两端使用相同的参数约束，SSH 实例和资源归属仍由客户机在执行时核实。
pub(crate) fn validate_exec(tool: &str, args: &Value) -> Result<(), String> {
    match tool {
        READ => Read::parse(args).map(|_| ()),
        JOB => Request::parse(args).map(|_| ()),
        _ => Err(INVALID.into()),
    }
}

pub(super) fn targets(resources: &[Resource], aliases: &[String]) -> Result<Vec<Resource>, String> {
    let selected = select(resources, aliases)?;
    if selected.iter().any(|target| target.engine != "ssh") {
        return Err(INVALID.into());
    }
    Ok(selected)
}

pub(crate) fn exec_specs() -> Vec<ToolSpec> {
    let alias = json!({"type":"string","pattern":"^ssh-[1-9][0-9]*$"});
    let targets = json!({"type":"array","items":alias,"minItems":1,"maxItems":MAX_RESOURCES,"uniqueItems":true});
    let diagnostic =
        json!({"type":"string","minLength":1,"maxLength":128,"description":command::HELP});
    let spec = |name: &str, description: &str, properties: Value, required: &[&str]| ToolSpec {
        name: name.into(),
        description: description.into(),
        input_schema: json!({"type":"object","properties":properties,"required":required,"additionalProperties":false}),
        read_only: name != PROPOSE,
    };
    vec![
        spec(READ, "Run one permitted diagnostic on selected shared SSH aliases. Only use commands listed in the command schema. / 在授权 SSH 会话并行执行一条白名单诊断命令。",
            json!({"targets":targets,"command":diagnostic}), &["targets","command"]),
        spec(JOB, "Start with targets and command. Poll status with job_id and after_seq=previous next_seq; check dropped and has_more. Cancel with job_id. / 启动、分段读取或停止 SSH 采样。",
            json!({
                "action":{"type":"string","enum":["start","status","cancel"]},
                "targets":targets,"command":diagnostic,
                "samples":{"type":"integer","minimum":1,"maximum":120,"default":default_samples()},
                "interval_secs":{"type":"integer","minimum":2,"maximum":60,"default":default_interval()},
                "job_id":{"type":"integer","minimum":1},"after_seq":{"type":"integer","minimum":0}
            }), &["action"]),
        spec(PROPOSE,"Submit one change for customer approval with alias, command and reason. Poll status with proposal_id. Never retry a pending request. / 提交单条变更，由客户逐次审批，凭提案 ID 查询结果。",
            json!({
                "action":{"type":"string","enum":["submit","status"]},"alias":alias,
                "command":{"type":"string","maxLength":128,"description":"systemctl or docker start|stop|restart NAME, or ethtool -G IFACE rx SIZE (16..4096). No shell syntax."},
                "reason":{"type":"string","minLength":1,"maxLength":500},
                "proposal_id":{"type":"string","minLength":1,"maxLength":128}
            }), &["action"]),
    ]
}
