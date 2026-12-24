export const agentWorkflows = [
  {
    id: "compose",
    title: "Docker / Compose 发布",
    prompt:
      "帮我检查当前项目的 Docker / Compose 发布流程。先只读定位部署文件和现有服务、核实目标与健康检查；展示将修改的内容、影响范围和可用回滚方案，确认后逐步执行；最后验证服务状态和实际健康端点。不要读取 .env 或输出凭据，不要直接重建全部服务。",
  },
  {
    id: "nginx",
    title: "Nginx 配置变更",
    prompt:
      "帮我修改 Nginx 配置并验证服务。先确认目标主机或容器、配置路径、具体修改要求和健康检查地址；信息缺失时先询问。只读检查当前配置，展示差异、影响范围和备份恢复方案。审批后备份并修改，独立执行 nginx -t 验证；失败立即停止，不 reload。语法通过后另行审批 reload，再检查实际健康端点。不要读取私钥、证书密钥或 .env，不自动回滚。",
  },
  {
    id: "logs",
    title: "日志排障",
    prompt:
      "帮我排查当前项目的异常。先只读确认服务和近期错误日志，限制时间范围及输出量，给出有证据的原因；需要修改时先展示方案，修改后复查同一问题。不要倾倒全部日志或读取凭据。",
  },
  {
    id: "service",
    title: "服务重启",
    prompt:
      "帮我重启当前项目对应的服务。先只读识别实际运行方式、服务名和依赖，明确影响范围及验证方式；目标不明确时先询问。经审批后只重启目标服务，再验证运行状态和健康检查，不影响其他服务。",
  },
  {
    id: "disk",
    title: "磁盘分析",
    prompt:
      "帮我只读分析磁盘空间，先确认文件系统和占用，再逐层定位大目录与日志，限制扫描范围与耗时。给出清理候选及用途，不自动删除或截断文件；清理操作需要另行明确授权。",
  },
] as const;

// shortcut: Nginx planning is model-guided; require a typed workflow before unattended changes.
export const NGINX_OPERATION_PROMPT = `# Nginx 配置任务
先确认目标主机或容器、实际配置文件、具体修改要求和健康检查地址；缺少信息时先询问，不猜默认路径或服务名。用只读命令核实配置及运行方式，只读取必要片段，不倾倒 nginx -T、私钥、凭据或 .env。
修改前展示具体差异、影响范围及已核实的旧状态。备份使用唯一的新路径，确认备份内容、权限与原文件对应；写入前核对原文件未被他人修改，目标变更或结果未知时停止核实。备份与修改都须经过现有审批，不能把它们标为 inspect。
配置写入使用 change，plan.verify.command 必须是独立的 nginx -t（可带已核实的绝对 -c 配置路径、-p 前缀、-e stderr；需要 sudo 时仅用 sudo -n）。不要使用 -q、-T、-g、-s 或拼接 reload；expect 填写真实配置路径对应的成功完整行。配置测试会打开引用文件，仍需人工确认。
语法验证失败后立即暂停；不 reload、不重启、不继续修改。回滚只恢复已核实的本次备份，另行确认，并以相同配置测试独立验证。无法安全恢复时说明原因，不伪造回滚能力。
语法通过只表示配置可解析，不表示服务已加载或业务健康。reload 必须是下一项单独的 change，沿用本次成功配置测试的执行目标、目录、nginx 可执行路径、-c 与 -p 参数；systemctl reload 只支持 nginx/nginx.service，且配置测试不能使用自定义前缀或非 /etc/nginx/nginx.conf 路径。主机、账户或目录变化后先重新核实并测试。所有 Nginx 变更都需要人工审批。
reload 的 plan.verify 使用带 -f/--fail 和正数最大总时长（-m/--max-time，最多 30 秒）的只读 HTTP 健康检查（例如 curl -f -sS -m 5 -o /dev/null -w '%{http_code}' http://已确认地址/health），expect 与用户确认的成功条件一致；先核实健康检查地址不触发业务写入。需要 Host/TLS 等当前验证格式不支持的参数时说明限制，不能改用无关端点凑成功。未完成 reload 与健康验证时，明确报告仅完成到哪一步，不宣称整个任务完成。`;
