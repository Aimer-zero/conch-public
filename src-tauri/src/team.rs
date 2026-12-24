//! Shared metadata is fetched on demand; team roles never authorize local command execution.
use crate::{store::Store, pty::SessionManager};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::Mutex;
use tauri::State;

const KEY: &str = "team.connection";
const SECRET: &str = "team.access";
const INCIDENT_FORBIDDEN: &str = "此命名空间没有有效临时授权，请刷新或联系团队管理员";
const INCIDENT_SCOPE_CHANGED: &str = "交接、集群或授权已变化，请刷新后重试";
const COMBINED_HISTORY_UNSUPPORTED: &str = "团队服务暂不支持合并复查";
const CREDENTIALS_REVOKED: &str = "团队凭据已过期或被撤销，请重新连接";
const MAX_CA_PEM_BYTES: usize = 64 * 1024;
static ACCESS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
#[derive(Serialize, Deserialize)]
struct Connection {
    url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ca_pem: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionStatus {
    url: String,
    custom_ca: bool,
}

fn ca_certificates(pem: &str) -> Result<Vec<reqwest::Certificate>, String> {
    const BEGIN: &str = "-----BEGIN CERTIFICATE-----";
    const END: &str = "-----END CERTIFICATE-----";
    let invalid = || "请选择只包含证书的 PEM 文件，大小上限为 64 KiB。".to_owned();
    let mut input = pem.trim();
    if input.is_empty() || pem.len() > MAX_CA_PEM_BYTES {
        return Err(invalid());
    }
    let mut certificates = Vec::new();
    while !input.is_empty() {
        let (body, rest) = input.strip_prefix(BEGIN).and_then(|value| value.split_once(END)).ok_or_else(invalid)?;
        if !body.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte.is_ascii_whitespace() || b"+/=".contains(&byte)) {
            return Err(invalid());
        }
        let block = &input[..input.len() - rest.len()];
        certificates.push(reqwest::Certificate::from_pem(block.as_bytes()).map_err(|_| invalid())?);
        input = rest.trim_start();
    }
    Ok(certificates)
}
fn endpoint(value: &str) -> Result<String, String> {
    if value.len()>2048||value.chars().any(char::is_control){return Err("团队地址过长或包含控制字符".into());}
    let u=reqwest::Url::parse(value.trim()).map_err(|_|"团队地址无效")?;
    let loopback=matches!(u.host_str(),Some("127.0.0.1"|"[::1]"));
    if !(u.scheme()=="https"||u.scheme()=="http"&&loopback)||u.host_str().is_none()||!u.username().is_empty()||u.password().is_some()||u.query().is_some()||u.fragment().is_some()||u.path()!="/" {
        return Err("请填写团队服务根地址；远程服务必须使用 HTTPS，仅本机回环允许 HTTP，地址不能含账号或参数。".into());
    }
    Ok(u.to_string().trim_end_matches('/').into())
}
fn route(method:&str,path:&str)->Result<(),String>{
    if let Some(id) = path.strip_prefix("/v1/incident-access/") {
        return if matches!(method, "GET" | "POST") && id.len() == 32
            && id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) { Ok(()) }
        else { Err("不支持的事故临时复查请求".into()) };
    }
    if let Some(access) = path.strip_prefix("/v1/cluster-access/") {
        let identifier = |id: &str| id.len() == 32 && id.bytes().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase());
        let target: Vec<_> = access.split('/').collect();
        return match (method, target.as_slice()) {
            ("GET" | "POST", [id]) | ("POST", [id, "review"]) if identifier(id) => Ok(()),
            ("DELETE", [id, grant]) if identifier(id) && identifier(grant) => Ok(()),
            _ => Err("不支持的 Kubernetes 临时访问请求".into()),
        };
    }
    let valid=match method {
        "GET"=>regex::Regex::new(r"^/v1/(me|members|spaces|resources(?:\?(?:after=[0-9]{1,15}|space=(?:default|[a-f0-9]{32})(?:&after=[0-9]{1,15})?|kind=(?:incident|incidentReview|cluster)(?:&after=[0-9]{1,15})?))?|resources/[a-f0-9]{32}(?:\?openIncident=1)?|incident-reviews/[a-f0-9]{32}(?:\?before=[1-9][0-9]{0,14})?|audit(?:\?before=[0-9]{1,15})?)$").unwrap().is_match(path),
        "POST"=>regex::Regex::new(r"^/v1/(members|spaces|resources|ops-audit|members/[a-f0-9]{32}/token|incident-reviews/[a-f0-9]{32})$").unwrap().is_match(path),
        "PUT"=>regex::Regex::new(r"^/v1/(members/[a-f0-9]{32}|resources/[a-f0-9]{32}|spaces/(?:default|[a-f0-9]{32}))$").unwrap().is_match(path),
        "DELETE"=>regex::Regex::new(r"^/v1/(resources/[a-f0-9]{32}|spaces/(?:default|[a-f0-9]{32}))$").unwrap().is_match(path),
        _=>false,
    };
    if valid{Ok(())}else{Err("不支持的团队请求".into())}
}
pub async fn request(url:&str,token:&str,method:&str,path:&str,body:Option<Value>)->Result<Value,String>{
    Connection { url: url.into(), ca_pem: None }.request(token, method, path, body).await
}

impl Connection {
    async fn request(&self,token:&str,method:&str,path:&str,body:Option<Value>)->Result<Value,String>{
        let url=endpoint(&self.url)?;route(method,path)?;
        if token.len()!=43||!token.bytes().all(|c|c.is_ascii_alphanumeric()||b"_-".contains(&c)){return Err("团队凭据格式无效".into());}
        if body.as_ref().is_some_and(|b|b.to_string().len()>128*1024){return Err("团队资料超过 128 KiB".into());}
        let mut client = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).no_proxy().timeout(std::time::Duration::from_secs(15));
        if let Some(pem) = &self.ca_pem {
            if !url.starts_with("https://") { return Err("企业 CA 证书仅用于 HTTPS 团队地址。".into()); }
            for certificate in ca_certificates(pem)? {
                client = client.add_root_certificate(certificate);
            }
        }
        let client=client.build().map_err(|_|"无法建立团队连接")?;
        let incident_review = path.starts_with("/v1/resources?kind=incidentReview");
        let open_incident = path.strip_suffix("?openIncident=1");
        let wire_path = if incident_review {
            path.replacen("kind=incidentReview", "kind=incident", 1)
        } else {
            open_incident.unwrap_or(path).to_owned()
        };
        let mut r=client.request(reqwest::Method::from_bytes(method.as_bytes()).map_err(|_|"请求类型无效")?,format!("{url}{wire_path}")).bearer_auth(token);
        if path.starts_with("/v1/resources") || path.starts_with("/v1/incident-access/") {
            r = r.header("X-Conch-Incident-Log-Query", "1").header("X-Conch-Incident-Bundle-Log-Query", "1");
        }
        if incident_review { r = r.header("X-Conch-Incident-Bundle", "1"); }
        if open_incident.is_some() { r = r.header("X-Conch-Incident-Open", "1"); }
        if let Some(body)=&body{r=r.json(body);}
        let temporary_incident = path.starts_with("/v1/incident-access/");
        let evidence_read = method == "POST" && (temporary_incident
            || path.starts_with("/v1/cluster-access/") && path.ends_with("/review"));
        let connection_error = |_| "团队服务连接失败或超时，请刷新核实后再重试；资料与草稿已保留";
        let mut response = r.try_clone().ok_or("无法构建团队请求")?.send().await.map_err(connection_error)?;
        if evidence_read {
            for delay in [150, 300, 600, 1200] {
                if response.status() != 503 || response.headers().get("X-Conch-Review-Busy").is_none_or(|value| value != "1") {
                    break;
                }
                let jitter = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |elapsed| u64::from(elapsed.subsec_nanos() % 100));
                drop(response);
                tokio::time::sleep(std::time::Duration::from_millis(delay + jitter)).await;
                response = r.try_clone().ok_or("无法构建团队请求")?.send().await.map_err(connection_error)?;
            }
        }
        if !response.status().is_success(){return Err(match response.status().as_u16(){
            403 if temporary_incident => INCIDENT_FORBIDDEN,
            404 | 409 if temporary_incident => INCIDENT_SCOPE_CHANGED,
            400 if temporary_incident && body.as_ref().is_some_and(|body|
                matches!(body["kind"].as_str(), Some("history" | "retainedHistory"))) => COMBINED_HISTORY_UNSUPPORTED,
            502 if temporary_incident => "团队服务无法读取该 Pod，请核对集群、Pod 身份和服务权限",
            503 if evidence_read => "同时复查的人数较多，请稍后重试；已取得的其他证据仍可查看",
            409 if path.starts_with("/v1/incident-reviews/") => "交接版本或复查结论已更新。请刷新核对后再保存。",
            400=>"团队资料字段无效，请检查必填项、端口范围、绝对目录与单行命令",401=>CREDENTIALS_REVOKED,403 if path.starts_with("/v1/cluster-access/")=>"临时访问未授权、已过期或已撤销，请刷新状态",403=>"当前团队角色无此权限，请刷新成员状态",404=>"共享资料不存在或已撤销",409=>"资料已变化或状态冲突，请刷新并合并；本次未覆盖",413=>"团队资料超过大小限制，请缩小内容后重试",429=>"团队请求过于频繁，请稍后重试",502 if path.starts_with("/v1/cluster-access/")=>"团队服务无法读取 Kubernetes 或资源已变化，请重新读取 Pods",_=>"团队请求失败，请检查服务状态",
        }.into());}
        let mut bytes=Vec::new();let mut stream=response.bytes_stream();
        while let Some(chunk)=stream.next().await{let chunk=chunk.map_err(|_|"团队响应中断，请刷新核实结果")?;if bytes.len()+chunk.len()>4*1024*1024{return Err("团队响应过大，已停止读取".into());}bytes.extend_from_slice(&chunk);}
        let value:Value=serde_json::from_slice(&bytes).map_err(|_|"团队响应格式无效")?;
        validate_response(method,path,&value,body.as_ref().and_then(|body| body["kind"].as_str()))?;
        Ok(value)
    }
}
fn validate_response(method:&str,path:&str,v:&Value,kind:Option<&str>)->Result<(),String>{
    fn identifier(v:&Value)->bool{v.as_str().is_some_and(|s|s.len()==32&&s.bytes().all(|b|b.is_ascii_hexdigit()&&!b.is_ascii_uppercase()))}
    fn member(v:&Value)->bool{identifier(&v["id"])&&v["name"].as_str().is_some_and(|s|!s.is_empty()&&s.chars().count()<=80)&&["viewer","editor","admin"].contains(&v["role"].as_str().unwrap_or(""))&&v["revision"].as_u64().is_some_and(|n|n>0)&&[Some(0),Some(1)].contains(&v["active"].as_u64())}
    fn uid(value: &Value) -> bool {
        value.as_str().is_some_and(|uid| !uid.is_empty() && uid.len() <= 128
            && uid.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-'))
    }
    fn incident_target(value: &Value) -> bool {
        let field = |key: &str| value[key].as_str().unwrap_or_default();
        let pod = field("pod");
        crate::kube::label(field("namespace")) && crate::kube::label(field("container"))
            && !pod.is_empty() && pod.len() <= 253 && pod.split('.').all(crate::kube::label)
            && uid(&value["uid"]) && value.get("clusterUid").is_none_or(uid)
    }
    fn resource(v:&Value)->bool{
        let kind = v["kind"].as_str().unwrap_or("");
        let data = &v["data"];
        let valid_data = if matches!(kind, "incident" | "incidentBundle") {
            let has_fields = |value: &Value, size| value.as_object().is_some_and(|fields| fields.len() == size);
            let log_query = data.get("logQuery");
            let query_valid = log_query.is_none_or(|query| {
                let mode = query["mode"].as_str().unwrap_or_default();
                let keyword = query.get("keyword");
                has_fields(query, 2 + usize::from(keyword.is_some())) && matches!(mode, "retained" | "loki")
                    && query["previous"].as_bool().is_some_and(|previous| !previous || mode == "retained")
                    && keyword.is_none_or(|value| value.as_str().is_some_and(|s| !s.is_empty() && s == s.trim()
                        && s.encode_utf16().count() <= 150 && !s.chars().any(char::is_control)))
            });
            let optional = usize::from(log_query.is_some());
            let target_valid = if kind == "incident" {
                has_fields(data, 7 + optional + usize::from(data.get("clusterUid").is_some())) && incident_target(data)
                    && (log_query.is_none() || data.get("clusterUid").is_some_and(uid))
            } else {
                has_fields(data, 4 + optional) && data["targets"].as_array().is_some_and(|items| {
                    let mut seen = std::collections::HashSet::new();
                    (2..=8).contains(&items.len()) && items.iter().all(|target| {
                        has_fields(target, 5 + usize::from(target.get("clusterUid").is_some())) && incident_target(target)
                            && (log_query.is_none() || target.get("clusterUid").is_some_and(uid))
                            && target["clusterLabel"].as_str().is_some_and(|label| !label.trim().is_empty() && label.chars().count() <= 240 && !label.chars().any(char::is_control))
                            && seen.insert((target["uid"].as_str(), target["container"].as_str()))
                    })
                })
            };
            let range = |key: &str| chrono::DateTime::parse_from_rfc3339(data[key].as_str().unwrap_or("")).ok();
            query_valid && target_valid && data["notes"].as_str().is_some_and(|notes| notes.chars().count() <= 4000 && !notes.contains('\0'))
                && ["since", "before"].iter().all(|key| data[*key].as_str().is_some_and(|stamp| stamp.len() == 24 && stamp.ends_with('Z')))
                && range("since").zip(range("before")).is_some_and(|(since, before)| before > since && before - since <= chrono::Duration::days(31))
        } else if kind == "cluster" {
            let uid = data["uid"].as_str().unwrap_or("");
            let namespace = data["namespace"].as_str().unwrap_or("");
            data.as_object().is_some_and(|fields| fields.len() == 3)
                && !uid.is_empty() && uid.len() <= 128 && uid.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
                && crate::kube::label(namespace)
                && data["notes"].as_str().is_some_and(|notes| notes.chars().count() <= 1000 && !notes.contains('\0'))
        } else {
            ["host", "template", "project", "kubeView", "aiTemplate", "windowLayout"].contains(&kind)
                && data.as_object().is_some_and(|d| d.len() <= 4 && d.values().all(|v| v.is_string() || v.is_u64()))
        };
        identifier(&v["id"]) && v["name"].as_str().is_some_and(|s| !s.is_empty() && s.chars().count() <= 80)
            && valid_data && v["revision"].as_u64().is_some_and(|n| n > 0) && v["updated"].is_u64()
    }
    fn token(v:&Value)->bool{v["token"].as_str().is_some_and(|s|s.len()==43&&s.bytes().all(|c|c.is_ascii_alphanumeric()||b"_-".contains(&c)))}
    fn grant(v: &Value) -> bool {
        identifier(&v["id"]) && identifier(&v["member"]) && v["expires"].as_u64().is_some_and(|n| n > 0)
    }
    let bounded = |value: &Value, max| value.as_str().is_some_and(|text| text.chars().count() <= max);
    let positive = |value: &Value| value.as_u64().is_some_and(|number| (1..10_u64.pow(15)).contains(&number));
    let review = |value: &Value| {
        identifier(&value["member"]) && positive(&value["seq"]) && positive(&value["version"])
            && value["updated"].as_u64().is_some_and(|time| (1..=253_402_300_799).contains(&time))
            && bounded(&value["name"], 80) && bounded(&value["note"], 1000)
            && matches!(value["outcome"].as_str(), Some("confirmed" | "followup" | "blocked"))
    };
    let review_page = |value: &Value| {
        positive(&value["revision"]) && value.get("own").is_some_and(|own| own.is_null() || review(own))
            && value["items"].as_array().is_some_and(|rows| rows.len() <= 20 && rows.iter().all(review))
            && value.get("next").is_some_and(|next| next.is_null() || positive(next))
    };
    let logs = |value: &Value| value["limited"].is_boolean() && value["text"].as_str().is_some_and(|s| s.len() <= 196608);
    let metrics = |value: &Value| {
        let bounds = value["start"].as_f64().zip(value["end"].as_f64());
        bounds.is_some_and(|(start, end)| start.is_finite() && end.is_finite() && start < end
            && end - start <= 31.0 * 86400.0 && value["step"].as_u64().is_some_and(|step| step > 0)
            && value.get("archivedPodUid").is_none_or(uid)
            && ["cpu", "memory"].iter().all(|key| value[*key].as_array().is_some_and(|points| points.len() <= 250
                && points.iter().all(|point| point.as_array().is_some_and(|pair| pair.len() == 2
                    && pair[0].as_f64().is_some_and(|time| start <= time && time < end)
                    && pair[1].as_f64().is_some_and(|sample| sample.is_finite() && sample >= 0.0))))))
    };
    let incident_grants = |access: &Value| access.get("combinedHistory").is_none_or(Value::is_boolean)
        && access.get("retainedHistory").is_none_or(Value::is_boolean)
        && access.get("batchHistory").is_none_or(Value::is_boolean)
        && access["items"].as_array().is_some_and(|rows| rows.len() <= 200 && rows.iter().all(|row|
        identifier(&row["id"]) && bounded(&row["name"], 80) && row["namespace"].as_str().is_some_and(crate::kube::label)
            && row["expires"].as_u64().is_some_and(|value| value > 0) && row.get("clusterUid").is_none_or(uid)
            && row.get("grantId").is_none_or(identifier)
            && ["archive", "metrics"].iter().all(|key| row.get(*key).is_none_or(Value::is_boolean))));
    let requested_kind = path.strip_prefix("/v1/resources?kind=").and_then(|query| query.split('&').next());
    let open_incident = path.strip_prefix("/v1/resources/").and_then(|value| value.strip_suffix("?openIncident=1"));
    let path=path.split('?').next().unwrap_or("");
    let space = |value: &Value| {
        let valid_id = value["id"].as_str().is_some_and(|id| id == "default" || identifier(&json!(id)));
        valid_id
            && bounded(&value["name"], 64)
            && bounded(&value["description"], 240)
            && value["created"].is_u64()
            && value["resourceCount"].is_u64()
    };
    let valid=if path.starts_with("/v1/spaces") {
        match method {
            "GET" => v["items"].as_array().is_some_and(|rows| rows.len() <= 64 && rows.iter().all(space)),
            "POST" | "PUT" => space(v),
            "DELETE" => v["revoked"] == true,
            _ => false,
        }
    } else if path.starts_with("/v1/incident-access/") {
        if method == "GET" {
            incident_grants(v)
        } else {
            match kind {
                Some("logs" | "archive") => logs(v),
                Some("metrics") => metrics(v),
                Some("batchHistory") => positive(&v["revision"]) && v["items"].as_array().is_some_and(|items|
                    (2..=8).contains(&items.len()) && items.iter().all(|item| {
                        let item_kind = item["kind"].as_str().unwrap_or("");
                        if item.as_object().is_none_or(|fields| fields.len() != 5)
                            || item["target"].as_u64().is_none_or(|index| index >= 8)
                            || !identifier(&item["shared"]) || !identifier(&item["grantId"])
                            || !matches!(item_kind, "logs" | "archive" | "metrics" | "history" | "retainedHistory") {
                            return false;
                        }
                        match item.get("data") {
                            Some(data) if matches!(item_kind, "history" | "retainedHistory") =>
                                data["revision"] == v["revision"] && data["grantId"] == item["grantId"]
                                && validate_response(method, path, data, Some(item_kind)).is_ok(),
                            Some(data) => data.as_object().is_some_and(|fields| fields.len() == 1)
                                && validate_response(method, path, &data[item_kind], Some(item_kind)).is_ok(),
                            None => matches!(item["error"].as_str(), Some("access" | "unavailable")),
                        }
                    })),
                Some("history" | "retainedHistory") => {
                    let (log_kind, other_kind) = if kind == Some("retainedHistory") { ("logs", "archive") } else { ("archive", "logs") };
                    identifier(&v["grantId"]) && v["revision"].as_u64().is_some_and(|n| n > 0)
                        && v.get(other_kind).is_none() && (v.get(log_kind).is_some() || v.get("metrics").is_some())
                        && v["errors"].as_object().is_some_and(|errors| errors.iter().all(|(key, error)|
                            (key == log_kind || key == "metrics") && error == "unavailable"))
                        && v.get(log_kind).map_or_else(|| v["errors"][log_kind] == "unavailable",
                            |value| v["errors"].get(log_kind).is_none() && logs(value))
                        && v.get("metrics").map_or_else(|| v["errors"]["metrics"] == "unavailable",
                            |value| v["errors"].get("metrics").is_none() && metrics(value))
                },
                Some("details") => bounded(&v["phase"], 80) && bounded(&v["node"], 253) && bounded(&v["created"], 40),
                Some("events") => v["limited"].is_boolean() && v["items"].as_array().is_some_and(|rows| rows.len() <= 50 && rows.iter().all(|row|
                    bounded(&row["type"], 80) && bounded(&row["reason"], 160) && bounded(&row["message"], 2000)
                        && bounded(&row["time"], 40))),
                _ => false,
            }
        }
    } else if path.starts_with("/v1/incident-reviews/") {
        review_page(v)
    } else if path.starts_with("/v1/cluster-access/") {
        match method {
            "GET" => v["configured"].is_boolean() && v.get("own").is_some_and(|value| value.is_null() || grant(value))
                && v["items"].as_array().is_some_and(|rows| rows.len() <= 200 && rows.iter().all(|entry| grant(entry) && entry["name"].is_string())),
            "POST" if path.ends_with("/review") => v["limited"].is_boolean() && (v["text"].as_str().is_some_and(|s| s.len() <= 196608)
                || v["items"].as_array().is_some_and(|rows| rows.len() <= 200 && rows.iter().all(|row| {
                    ["name", "uid", "phase"].iter().all(|field| row[*field].is_string())
                        && row["containers"].as_array().is_some_and(|containers| containers.iter().all(Value::is_string))
                }))),
            "POST" => grant(v),
            "DELETE" => v["revoked"] == true,
            _ => false,
        }
    } else if let Some(id) = open_incident {
        let incident = matches!(v["kind"].as_str(), Some("incident" | "incidentBundle"));
        v["id"] == id && resource(v)
            && v.get("reviewAccess").is_none_or(|access| incident && incident_grants(access))
            && v.get("reviewReceipts").is_none_or(|receipts| incident && receipts["revision"] == v["revision"] && review_page(receipts))
    } else if path=="/v1/me"{member(v)}
        else if method=="GET"&&path=="/v1/members"{v["items"].as_array().is_some_and(|a|a.len()<=200&&a.iter().all(member))}
        else if method=="POST"&&path.starts_with("/v1/members"){token(v)}
        else if method=="PUT"&&path.starts_with("/v1/members/"){v["updated"]==true}
        else if method=="DELETE"{v["revoked"]==true}
        else if method=="POST"&&path=="/v1/ops-audit"{v["recorded"]==true}
        else if method=="GET"&&["/v1/resources","/v1/audit"].contains(&path){
            (v.get("next").is_some_and(|v|v.is_null()||v.as_u64().is_some_and(|n|n>0)))&&v["items"].as_array().is_some_and(|rows|rows.len()<=50&&rows.iter().all(|r|if path=="/v1/resources" {
                let kind = r["kind"].as_str().unwrap_or("");
                resource(r) && match requested_kind {
                    Some("incidentReview") => matches!(kind, "incident" | "incidentBundle"),
                    Some(expected) => kind == expected,
                    None => matches!(kind, "host" | "template" | "project" | "kubeView" | "aiTemplate" | "windowLayout"),
                }
            }else{r["id"].is_u64()&&r["created"].is_u64()&&["actor","action","target"].iter().all(|k|r[k].is_string())}))
        }else{resource(v)};
    if valid{Ok(())}else{Err("团队响应格式无效，未采用不完整资料".into())}
}
fn config(store:&Store)->Result<Connection,String>{serde_json::from_str(&store.setting_get(KEY)?.ok_or("请先连接团队服务")?).map_err(|_|"团队连接记录无效，请重新连接".into())}
fn credential()->Result<String,String>{crate::secrets::get(SECRET)?.ok_or_else(||"团队凭据不存在，请重新连接".into())}
#[tauri::command(async)]
pub fn team_status(store:State<'_,Mutex<Store>>)->Result<Option<ConnectionStatus>,String>{
    let s=store.lock().map_err(|e|e.to_string())?;
    s.setting_get(KEY)?.filter(|value| !value.is_empty()).map(|value| {
        let cfg: Connection = serde_json::from_str(&value).map_err(|_| "团队连接记录损坏，请重新连接")?;
        Ok(ConnectionStatus { url: cfg.url, custom_ca: cfg.ca_pem.is_some() })
    }).transpose()
}
#[tauri::command]
pub async fn team_connect(store:State<'_,Mutex<Store>>,url:String,token:String,ca_pem:Option<String>)->Result<Value,String>{
    let _access=ACCESS.lock().await;let url=endpoint(&url)?;
    let ca_pem = match ca_pem {
        Some(pem) if pem.is_empty() => None,
        Some(pem) => Some(pem),
        None => {
            let s = store.lock().map_err(|e| e.to_string())?;
            config(&s).ok().filter(|saved| saved.url == url).and_then(|saved| saved.ca_pem)
        }
    };
    let cfg = Connection { url, ca_pem };
    let me=cfg.request(&token,"GET","/v1/me",None).await?;
    if !["viewer","editor","admin"].contains(&me["role"].as_str().unwrap_or(""))||me["id"].as_str().is_none(){return Err("团队身份响应无效".into());}
    let saved = serde_json::to_string(&cfg).map_err(|_| "无法保存团队连接配置")?;
    crate::credentials::save_setting_with_secret_async(&store, KEY.into(), saved, SECRET.into(), token).await?;
    Ok(me)
}
#[tauri::command]
pub async fn team_disconnect(store:State<'_,Mutex<Store>>)->Result<(),String>{
    let _access=ACCESS.lock().await;
    tokio::task::spawn_blocking(|| crate::secrets::delete(SECRET)).await.map_err(|e|e.to_string())??;
    store.lock().map_err(|e|e.to_string())?.conn.execute("DELETE FROM settings WHERE key=?1",[KEY]).map_err(|e|e.to_string())?;
    Ok(())
}
#[tauri::command]
pub async fn team_request(store:State<'_,Mutex<Store>>,method:String,path:String,body:Option<Value>)->Result<Value,String>{
    let _access=ACCESS.lock().await;
    let cfg={config(&*store.lock().map_err(|e|e.to_string())?)?};
    let token=tokio::task::spawn_blocking(credential).await.map_err(|e|e.to_string())??;
    if method == "POST" && path.starts_with("/v1/incident-access/") {
        if let Some(archive) = body.as_ref().filter(|value| value["kind"] == "history").cloned() {
            let result = incident_history(&cfg, &token, &path, archive, None, "archive").await?;
            if let Some(error) = result["errors"].as_object().and_then(|errors| errors.values().find_map(Value::as_str)) {
                return Err(error.to_owned());
            }
            return Ok(result);
        }
    }
    cfg.request(&token,&method,&path,body).await
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
enum IncidentHistorySource {
    Archive,
    Logs,
    Metrics,
}

impl IncidentHistorySource {
    fn kind(self) -> &'static str {
        match self { Self::Archive => "archive", Self::Logs => "logs", Self::Metrics => "metrics" }
    }
}

fn incident_scope_error(error: &str) -> bool {
    matches!(error, INCIDENT_FORBIDDEN | INCIDENT_SCOPE_CHANGED | CREDENTIALS_REVOKED)
}

async fn incident_history(cfg: &Connection, token: &str, path: &str, body: Value,
    only: Option<IncidentHistorySource>, log_kind: &'static str) -> Result<Value, String> {
    let read = |kind: &'static str| {
        let mut body = body.clone();
        body["kind"] = json!(kind);
        cfg.request(token, "POST", path, Some(body))
    };
    if let Some(source) = only {
        let kind = source.kind();
        return read(kind).await.map(|value| json!({ (kind): value }));
    }
    let (logs, usage) = tokio::join!(read(log_kind), read("metrics"));
    match (logs, usage) {
        (Err(error), _) if incident_scope_error(&error) => Err(error),
        (_, Err(error)) if incident_scope_error(&error) => Err(error),
        (Ok(logs), Ok(metrics)) => Ok(json!({(log_kind): logs, "metrics": metrics})),
        (Ok(logs), Err(error)) => Ok(json!({(log_kind): logs, "errors": {"metrics": error}})),
        (Err(error), Ok(metrics)) => Ok(json!({"metrics": metrics, "errors": {(log_kind): error}})),
        (Err(error), Err(_)) => Err(error),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct IncidentHistoryTarget {
    target: u8,
    shared: String,
    kind: Option<IncidentHistorySource>,
    grant_id: Option<String>,
}

fn combined_incident_data(mut response: Value, revision: u64, grant_id: &str) -> Result<Value, String> {
    if response["revision"] != revision || response["grantId"] != grant_id {
        return Err(INCIDENT_SCOPE_CHANGED.into());
    }
    let Some(data) = response.as_object_mut() else { return Err("团队响应格式无效".into()); };
    data.remove("revision");
    data.remove("grantId");
    for (kind, message) in [("archive", "团队服务无法读取 Loki 历史日志"), ("logs", "团队服务无法读取节点保留日志"),
        ("metrics", "团队服务无法读取 CPU / 内存历史")] {
        if response["errors"].get(kind).is_some() {
            response["errors"][kind] = json!(message);
        }
    }
    Ok(response)
}

fn incident_batch_results(response: Value, requests: &[Value], revision: u64) -> Result<Vec<Value>, String> {
    let items = response["items"].as_array().filter(|items| items.len() == requests.len() && response["revision"] == revision)
        .ok_or(INCIDENT_SCOPE_CHANGED)?;
    requests.iter().zip(items).map(|(request, item)| {
        if ["target", "shared", "grantId", "kind"].iter().any(|key| item[*key] != request[*key]) {
            return Err(INCIDENT_SCOPE_CHANGED.into());
        }
        let target = request["target"].clone();
        if let Some(data) = item.get("data") {
            let data = if matches!(request["kind"].as_str(), Some("history" | "retainedHistory")) {
                combined_incident_data(data.clone(), revision, request["grantId"].as_str().ok_or(INCIDENT_SCOPE_CHANGED)?)?
            } else { data.clone() };
            return Ok(json!({"target": target, "data": data}));
        }
        match item["error"].as_str() {
            Some("access") => Ok(json!({"target": target, "authorized": false, "error": "临时授权与目标不匹配、已撤销或过期，请刷新授权。"})),
            Some("unavailable") => Ok(json!({"target": target, "authorized": true, "error": "团队服务暂时无法读取此目标的历史数据。"})),
            _ => Err("团队响应格式无效".into()),
        }
    }).collect()
}

async fn target_history(cfg: &Connection, token: &str, path: &str, revision: u64,
    target: &IncidentHistoryTarget, combined_history: bool, retained: bool) -> (bool, Result<Value, String>) {
    let body = json!({"target": target.target, "revision": revision, "shared": target.shared});
    let log_kind = if retained { "logs" } else { "archive" };
    if let Some(grant_id) = target.grant_id.as_ref().filter(|_| combined_history && target.kind.is_none()) {
        let mut combined = body.clone();
        combined["kind"] = json!(if retained { "retainedHistory" } else { "history" });
        combined["grantId"] = json!(grant_id);
        match cfg.request(token, "POST", path, Some(combined)).await {
            Ok(response) => return (true, combined_incident_data(response, revision, grant_id)),
            Err(error) if error == COMBINED_HISTORY_UNSUPPORTED => {}
            Err(error) => return (false, Err(error)),
        }
    }
    (false, incident_history(cfg, token, path, body, target.kind, log_kind).await)
}

#[tauri::command]
pub(crate) async fn team_incident_histories(store: State<'_, Mutex<Store>>, incident: String, revision: u64,
    targets: Vec<IncidentHistoryTarget>, combined_history: Option<bool>, retained: Option<bool>, batch_history: Option<bool>) -> Result<Vec<Value>, String> {
    let path = format!("/v1/incident-access/{incident}");
    route("POST", &path)?;
    let mut seen = std::collections::HashSet::new();
    if targets.is_empty() || targets.len() > 8 || revision == 0 || !targets.iter().all(|target|
        target.target < 8 && seen.insert(target.target) && route("GET", &format!("/v1/cluster-access/{}", target.shared)).is_ok()
            && target.grant_id.as_ref().is_none_or(|id| route("GET", &format!("/v1/cluster-access/{id}")).is_ok())) {
        return Err("批量复查需要 1 至 8 个不同目标及有效授权。".into());
    }
    let _access = ACCESS.lock().await;
    let cfg = {config(&*store.lock().map_err(|e|e.to_string())?)?};
    let token = credential()?;
    let combined_history = combined_history == Some(true);
    let retained = retained == Some(true);
    if batch_history == Some(true) && targets.len() > 1 && targets.iter().all(|target| target.grant_id.is_some()) {
        let requests: Vec<_> = targets.iter().map(|target| json!({
            "target": target.target, "shared": target.shared, "grantId": target.grant_id,
            "kind": target.kind.map(IncidentHistorySource::kind).unwrap_or(if retained { "retainedHistory" } else { "history" }),
        })).collect();
        let response = cfg.request(&token, "POST", &path, Some(json!({
            "kind": "batchHistory", "revision": revision, "targets": requests,
        }))).await?;
        return incident_batch_results(response, &requests, revision);
    }
    let mut results = Vec::with_capacity(targets.len());
    for chunk in targets.chunks(2) {
        results.extend(futures_util::future::join_all(chunk.iter().map(|target| target_history(
            &cfg, &token, &path, revision, target, combined_history, retained,
        ))).await);
    }
    if let [(true, Ok(data))] = results.as_slice() {
        // The server verified this target's exact grant and incident revision after both reads.
        return Ok(vec![json!({"target": targets[0].target, "data": data})]);
    }
    let record_path = format!("/v1/resources/{incident}");
    let (record, grants) = if combined_history {
        let record = cfg.request(&token, "GET", &format!("{record_path}?openIncident=1"), None).await?;
        let grants = match record.get("reviewAccess") {
            Some(access) => access.clone(),
            None => cfg.request(&token, "GET", &path, None).await?,
        };
        (record, grants)
    } else {
        tokio::try_join!(
            cfg.request(&token, "GET", &record_path, None),
            cfg.request(&token, "GET", &path, None),
        )?
    };
    if record["revision"] != revision {
        return Err("交接内容已更新，请刷新后重新复查。".into());
    }
    let grants = grants["items"].as_array().ok_or("团队授权响应无效。")?;
    Ok(targets.into_iter().zip(results).map(|(target, (_, result))| {
        let source = match record["kind"].as_str() {
            Some("incidentBundle") => record["data"]["targets"].get(usize::from(target.target)),
            Some("incident") if target.target == 0 => Some(&record["data"]),
            _ => None,
        };
        if !source.is_some_and(|source| grants.iter().any(|grant| grant["id"] == target.shared
            && target.grant_id.as_ref().is_none_or(|id| grant["grantId"] == *id)
            && grant["namespace"] == source["namespace"]
            && source.get("clusterUid").is_none_or(|uid| grant["clusterUid"] == *uid))) {
            return json!({"target": target.target, "error": "临时授权与目标不匹配、已撤销或过期，请刷新授权。", "authorized": false});
        }
        match result {
            Ok(data) => json!({"target": target.target, "data": data}),
            Err(error) => json!({"target": target.target, "authorized": !incident_scope_error(&error), "error": error}),
        }
    }).collect())
}
#[tauri::command]
pub async fn team_publish_operation(store: State<'_, Mutex<Store>>, id: i64) -> Result<(), String> {
    use std::hash::{Hash, Hasher};
    let _access = ACCESS.lock().await;
    let (cfg, entry) = {
        let db = store.lock().map_err(|e| e.to_string())?;
        (config(&db)?, crate::ops_activity::entry(&db, id)?)
    };
    let mut key = std::collections::hash_map::DefaultHasher::new();
    (id, &entry.time, &entry.operation, &entry.target, &entry.outcome).hash(&mut key);
    let body = json!({
        "key": format!("{:016x}", key.finish()), "operation": entry.operation,
        "target": entry.target, "outcome": entry.outcome,
    });
    cfg.request(&credential()?, "POST", "/v1/ops-audit", Some(body)).await?;
    Ok(())
}
#[tauri::command]
pub async fn team_import(store:State<'_,Mutex<Store>>,mgr:State<'_,SessionManager>,targets:State<'_,crate::agent_target::Targets>,id:String,sid:Option<String>,expected_target:Option<String>)->Result<Value,String>{
    let _access=ACCESS.lock().await;
    let initial=sid.as_ref().and_then(|sid|{
        let identity=mgr.connection_identity(sid).ok()?;
        let target=targets.expected(&mgr,sid,expected_target.as_deref()).ok()?;
        let scope=target.project_scope(&mgr.project_scope(sid).ok()?);
        Some((identity,target,scope))
    });
    let cfg={config(&*store.lock().map_err(|e|e.to_string())?)?};let token=credential()?;
    let resource=cfg.request(&token,"GET",&format!("/v1/resources/{id}"),None).await?;
    let kind=resource["kind"].as_str().ok_or("共享资料缺少类型")?;
    let data=&resource["data"];let name=resource["name"].as_str().filter(|s|!s.trim().is_empty()&&s.chars().count()<=80).ok_or("共享名称无效")?;
    let s=store.lock().map_err(|e|e.to_string())?;
    let tx=s.conn.unchecked_transaction().map_err(|e|e.to_string())?;
    let result:Result<Value,String>=match kind {
        "host"=>{
            let input:crate::store::HostInput=serde_json::from_value(json!({"id":null,"alias":name,"host":data["host"],"port":data["port"],"username":data["username"],"group_name":data["group"],"auth_type":"agent","password":null,"key_path":null})).map_err(|_|"共享主机格式无效")?;
            crate::preferences::validate_host(&input)?;
            let existing=s.host_list()?.into_iter().find(|h|h.alias==name&&h.host==input.host&&h.port==input.port&&h.username==input.username);
            let host=match existing {Some(h)=>h,None=>s.host_save(input)?};
            Ok(json!({"message":"已添加本机主机记录；认证使用你自己的 SSH Agent，未连接或执行命令","hostId":host.id}))
        },
        "template"=>{
            let raw=s.setting_get("terminal.snippets")?.unwrap_or_else(||"[]".into());
            let mut items:Vec<crate::snippets::Snippet>=serde_json::from_str(&raw).map_err(|_|"本机常用命令损坏，原数据已保留")?;
            crate::snippets::validate(&items)?;
            let command=data["command"].as_str().ok_or("共享命令格式无效")?;
            if !items.iter().any(|i|i.name==name&&i.command==command){items.push(crate::snippets::Snippet{id:format!("team-{id}-{}",resource["revision"].as_u64().ok_or("共享版本无效")?),name:name.into(),command:command.into()});}
            crate::snippets::validate(&items)?;s.setting_set("terminal.snippets",&serde_json::to_string(&items).map_err(|e|e.to_string())?)?;
            Ok(json!({"message":"已保存为本机常用命令，未执行"}))
        },
        "project"=>{
            let sid=sid.ok_or("请先选中已连接的目标")?;
            let (identity,original_target,scope)=initial.ok_or("导入前的连接尚未验证，请重新选择目标")?;
            let target=targets.expected(&mgr,&sid,expected_target.as_deref())?;
            if !std::sync::Arc::ptr_eq(&identity,&mgr.connection_identity(&sid)?)||target.id!=original_target.id||target.generation!=original_target.generation||scope!=target.project_scope(&mgr.project_scope(&sid)?) {
                return Err("读取共享资料期间连接身份或目标已变化，未导入；请重新核实目标。".into());
            }
            let key=format!("projects.v1:{}",url_encode(&scope));
            let raw=s.setting_get(&key)?.unwrap_or_else(||"[]".into());let mut items:Vec<Value>=serde_json::from_str(&raw).map_err(|_|"本机项目资料损坏，原数据已保留")?;
            validate_projects(&s,&items)?;
            if items.len()>=20||items.iter().any(|p|p["name"].as_str()==Some(name)){return Err("同名项目已存在或项目数量已满，未覆盖，请在项目资料中合并".into());}
            for key in ["directory","deployment","service","instructions"]{let v=data[key].as_str().ok_or("共享项目字段无效")?;if v.len()>16000||v.contains('\0'){return Err("共享项目字段超出限制".into());}}
            let directory=data["directory"].as_str().unwrap();if !directory.starts_with('/')&&!regex::Regex::new(r"^[A-Za-z]:[\\/]").unwrap().is_match(directory){return Err("项目需要绝对目录".into());}
            let now:String=s.conn.query_row("SELECT strftime('%Y-%m-%dT%H:%M:%fZ','now')",[],|r|r.get(0)).map_err(|e|e.to_string())?;
            items.push(json!({"id":format!("team-{id}"),"name":name,"directory":directory,"deployment":data["deployment"],"service":data["service"],"instructions":data["instructions"],"confirmedAt":now,"environment":"imported-team-requires-verification","source":format!("团队 {} · 版本 {}",cfg.url,resource["revision"])}));
            validate_projects(&s,&items)?;
            s.setting_set(&key,&serde_json::to_string(&items).map_err(|e|e.to_string())?)?;
            Ok(json!({"message":"已保存到当前目标的项目资料；执行前仍需核实环境，不包含执行授权"}))
        },
        _=>Err("不支持导入此共享类型".into()),
    };
    let result=result?;
    s.audit_add(0,&format!("team import {kind} {id}"),"safe",&format!("{} revision:{}",cfg.url,resource["revision"]),"team_imported")?;
    tx.commit().map_err(|e|e.to_string())?;
    Ok(result)
}
fn validate_projects(store:&Store,items:&[Value])->Result<(),String>{
    let mut ids=std::collections::HashSet::new();
    let id_re = regex::Regex::new(r"^[\w-]{1,80}$").unwrap();
    let win_dir_re = regex::Regex::new(r"^[A-Za-z]:[\\/]").unwrap();
    for p in items{
        let fields=["id","name","directory","deployment","service","instructions","confirmedAt","environment"];
        let valid=items.len()<=20&&fields.iter().all(|k|p[k].as_str().is_some_and(|v|v.encode_utf16().count()<=4000&&!v.contains('\0')))
            &&p["id"].as_str().is_some_and(|id|id_re.is_match(id)&&ids.insert(id.to_owned()))
            &&p["name"].as_str().is_some_and(|s|!s.trim().is_empty())
            &&p.get("source").is_none_or(|s|s.is_null()||s.as_str().is_some_and(|v|v.len()<=4000&&!v.contains('\0')))
            &&p["directory"].as_str().is_some_and(|s|!s.chars().any(char::is_control)&&(s.starts_with('/')||win_dir_re.is_match(s)));
        let date:bool=store.conn.query_row("SELECT julianday(?1) IS NOT NULL",[p["confirmedAt"].as_str().unwrap_or("")],|r|r.get(0)).map_err(|e|e.to_string())?;
        if !valid||!date{return Err("本机项目资料损坏或超出限制，原数据已保留".into());}
    }
    Ok(())
}
fn url_encode(value:&str)->String{
    value.bytes().map(|c|if c.is_ascii_alphanumeric()||b"-_.!~*'()".contains(&c){(c as char).to_string()}else{format!("%{c:02X}")}).collect()
}
