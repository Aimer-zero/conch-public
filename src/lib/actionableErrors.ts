import { getLocale, type Locale, tr } from "./i18n";

export interface ActionableError {
  category:
    | "ssh_x11_untrusted"
    | "ssh_auth"
    | "ssh_kex_mismatch"
    | "ssh_proxy_error"
    | "ssh_jump_error"
    | "ssh_network"
    | "kubectl_missing"
    | "kubeconfig_invalid"
    | "model_401"
    | "model_429"
    | "docker_permission"
    | "docker_daemon"
    | "unknown";
  cause: string;
  nextStep: string;
  formatted: string;
}

/**
 * Turn raw SSH, kubectl, kubeconfig, LLM provider, and Docker errors into a clear
 * cause + actionable next step (respecting the current UI locale).
 */
export function formatActionableError(raw: unknown, locale: Locale = getLocale()): ActionableError {
  const msg = raw instanceof Error ? raw.message : String(raw ?? "");
  const en = locale === "en";

  const make = (
    category: ActionableError["category"],
    zhCause: string,
    zhNext: string,
    enCause: string,
    enNext: string,
  ): ActionableError => {
    const cause = en ? enCause : zhCause;
    const nextStep = en ? enNext : zhNext;
    return {
      category,
      cause,
      nextStep,
      formatted: tr(en, "runbooks.next", { cause, nextStep, msg }),
    };
  };

  if (msg.includes("X11_UNTRUSTED_UNAVAILABLE")) {
    return make(
      "ssh_x11_untrusted",
      "无法创建受限 X11 授权",
      "检查本地 DISPLAY、xauth 和 X Server 的 SECURITY 扩展，或关闭该主机的 X11 转发",
      "Unable to create an untrusted X11 authorization",
      "Check DISPLAY, xauth, and your X server’s SECURITY extension, or turn off X11 forwarding for this host",
    );
  }

  // 1. Missing kubectl
  if (/未找到\s*kubectl|kubectl.*(?:not found|no such file|ENOENT)/i.test(msg)) {
    return make(
      "kubectl_missing",
      "本机未找到 kubectl 可执行文件",
      "安装 kubectl 并确保其在系统 PATH 中，重启 Conch 后重试",
      "kubectl executable not found on PATH",
      "Install kubectl, ensure it is on your system PATH, then restart Conch",
    );
  }

  // 2. Invalid kubeconfig / x509 / context missing
  if (
    /kubeconfig|context\s+["']?[^"']+["']?\s+does not exist|x509:|certificate signed by unknown authority|Unable to connect to the server/i.test(
      msg,
    )
  ) {
    return make(
      "kubeconfig_invalid",
      "Kubeconfig 配置无效或无法连通集群 API",
      "在「集群与容器 → 添加集群」重新选择有效的 kubeconfig，或在终端运行 `kubectl config view` 核对证书与上下文",
      "Invalid kubeconfig or unreachable Kubernetes API server",
      "Re-import a valid kubeconfig under Apps -> Add Cluster, or run `kubectl config view` to check contexts and certificates",
    );
  }

  // 3. LLM 401 / Invalid API key
  if (
    /\b401\b|Unauthorized|invalid[_ ]api[_ ]key|Incorrect API key|认证失败.*API Key|API Key.*无效/i.test(msg)
  ) {
    return make(
      "model_401",
      "模型接口鉴权失败（HTTP 401）",
      "前往「设置 → 模型连接」检查 API Key 是否正确、未过期，并核对接口地址",
      "Model API authentication failed (HTTP 401)",
      "Open Settings -> Model Providers and verify your API key and base URL",
    );
  }

  // 4. LLM 429 / Quota / Rate limit
  if (/\b429\b|rate[_ ]?limit|too many requests|quota|insufficient_quota|限流|额度不足/i.test(msg)) {
    return make(
      "model_429",
      "模型接口限流或额度不足（HTTP 429）",
      "稍后重试、检查账户余额，或在「设置 → Agent 与规则」配置降级备选模型",
      "Model API rate limited or quota exceeded (HTTP 429)",
      "Retry shortly, check provider quota, or configure a fallback model in Settings -> Agent & Rules",
    );
  }

  // 5. Docker permission denied
  if (
    /docker\.sock.*permission denied|Got permission denied while trying to connect to the Docker/i.test(msg)
  ) {
    return make(
      "docker_permission",
      "当前账户无权访问 Docker 守护进程",
      "将登录用户加入 docker 组（`sudo usermod -aG docker $USER`）并重新登录，或切换具备 Docker 权限的 SSH 账号",
      "Permission denied accessing the Docker socket",
      "Add your user to the `docker` group (`sudo usermod -aG docker $USER`) and re-login, or connect with an authorized SSH account",
    );
  }

  // 6. Docker daemon unreachable
  if (/Cannot connect to the Docker daemon|Is the docker daemon running|docker.*not running/i.test(msg)) {
    return make(
      "docker_daemon",
      "无法连接 Docker 服务",
      "确认本机或远端主机上的 Docker Desktop / dockerd 已启动",
      "Cannot connect to the Docker daemon",
      "Start Docker Desktop or ensure dockerd is running on the target host",
    );
  }

  // 7. SSH legacy algorithm / KEX / cipher / MAC negotiation failure
  if (
    /no common (?:kex|cipher|mac|key)|no matching (?:key exchange|cipher|mac|host key)|algorithm negotiation|kex.*(?:fail|mismatch)|ssh-rsa.*(?:not supported|rejected)/i.test(
      msg,
    )
  ) {
    return make(
      "ssh_kex_mismatch",
      "SSH 加密算法协商失败（目标可能是老旧 Linux 或网络设备）",
      "在主机编辑 →「网络与安全」中开启「兼容老旧 SSH 算法」后重试",
      "SSH algorithm negotiation failed (target may be a legacy Linux host or network device)",
      "Open Host Settings -> Network & Security and enable 'Legacy SSH algorithm compatibility', then retry",
    );
  }

  if (msg.includes("SSH_PROXY_AUTH_REQUIRED")) {
    return make(
      "ssh_proxy_error",
      "代理需要账号密码认证",
      "编辑连接，填写代理账号和密码；修改代理地址或账号后需重新填写密码",
      "Proxy credentials are required",
      "Edit the connection and enter the proxy username and password; re-enter the password after changing the proxy address or account",
    );
  }
  if (msg.includes("SSH_PROXY_AUTH_REJECTED")) {
    return make(
      "ssh_proxy_error",
      "代理拒绝了账号密码",
      "检查代理凭据和账号权限；HTTP 代理需支持 Basic 认证",
      "The proxy rejected authentication",
      "Check the proxy credentials and account permissions; HTTP proxies must support Basic authentication",
    );
  }
  if (msg.includes("SSH_PROXY_AUTH_METHOD_REJECTED")) {
    return make(
      "ssh_proxy_error",
      "代理不支持所选认证方式",
      "确认 SOCKS5 代理支持账号密码认证；无认证代理请清空代理账号和密码",
      "The proxy does not support the selected authentication method",
      "Verify SOCKS5 username/password support; clear proxy credentials for an anonymous proxy",
    );
  }
  if (msg.includes("SSH_PROXY_AUTH_INVALID")) {
    return make(
      "ssh_proxy_error",
      "代理凭据格式无效",
      "账号不能含控制字符；HTTP 账号不能含冒号；SOCKS5 账号和密码各不超过 255 字节",
      "Invalid proxy credentials",
      "Usernames cannot contain control characters or, for HTTP, colons; SOCKS5 usernames and passwords must each be at most 255 bytes",
    );
  }
  if (msg.includes("SSH_CREDENTIAL_ROLLBACK_FAILED")) {
    return make(
      "ssh_auth",
      "凭据保存失败，未能完整恢复配置",
      "检查钥匙串权限，并重新打开连接配置确认后保存凭据",
      "Credential saving failed and the configuration could not be fully restored",
      "Check keychain access, reopen the connection settings, verify them, and save the credentials again",
    );
  }
  // 8. SSH proxy / ProxyCommand chain failure
  if (
    /via (?:HTTP proxy|SOCKS5 proxy|ProxyCommand)|HTTP 代理|SOCKS5 代理|ProxyCommand.*(?:失败|退出|not found|ENOENT)|407 Proxy Authentication/i.test(
      msg,
    )
  ) {
    return make(
      "ssh_proxy_error",
      "代理链路连接失败（HTTP / SOCKS5 / ProxyCommand）",
      "检查本地代理服务是否运行、代理端口是否可达，或确认 ProxyCommand 命令已在系统 PATH 中",
      "SSH proxy chain failed (HTTP / SOCKS5 / ProxyCommand)",
      "Verify your local proxy is running and reachable, or check that the ProxyCommand binary is on PATH",
    );
  }

  // 9. SSH jump-host forwarding failure
  if (/direct-tcpip|channel_open_direct_tcpip|跳板.*(?:失败|关闭|断开|超时|循环)/i.test(msg)) {
    return make(
      "ssh_jump_error",
      "跳板机链路转发失败",
      "确认跳板主机在线、未禁用 TCP 转发（AllowTcpForwarding yes），并检查跳板链与目标地址是否可达",
      "Jump-host TCP forwarding failed",
      "Ensure the jump host is online with AllowTcpForwarding enabled and can reach the target host",
    );
  }

  // 10. SSH authentication failure
  if (msg.includes("SSH_AUTH_INTERACTIVE_REQUIRED")) {
    return make(
      "ssh_auth",
      "服务器需要继续人工验证",
      "通过主机连接按钮完成验证码等后续认证；连接测试和后台任务无法代填验证码",
      "The server requires additional interactive verification",
      "Open the host connection to complete the additional challenge; connection tests and background tasks cannot answer it",
    );
  }
  if (msg.includes("SSH_AUTH_ADDITIONAL_METHOD_UNSUPPORTED")) {
    return make(
      "ssh_auth",
      "服务器要求尚不支持的后续认证方式",
      "核对服务端 AuthenticationMethods；当前支持密钥、证书或 Agent 后继续键盘交互验证",
      "The server requires an unsupported additional authentication method",
      "Check the server's AuthenticationMethods; keys, certificates, and agents can continue with keyboard-interactive verification",
    );
  }
  if (/SSH_AUTH_(?:TIMEOUT|TOO_MANY_ROUNDS|INVALID_CHALLENGE|INVALID_RESPONSE)/.test(msg)) {
    return make(
      "ssh_auth",
      "SSH 交互认证未完成",
      "重新连接并及时完成验证；若持续失败，请核对服务端认证提示、轮数和超时配置",
      "SSH interactive authentication did not complete",
      "Reconnect and complete the challenge promptly; if it persists, check the server's prompts, authentication rounds, and timeouts",
    );
  }
  if (/auth failed|authentication failed|permission denied \(publickey|认证失败|密码或密钥/i.test(msg)) {
    return make(
      "ssh_auth",
      "SSH 认证失败",
      "检查用户名、密码或私钥文件路径与权限（`chmod 600`），必要时在主机编辑中切换认证方式",
      "SSH authentication failed",
      "Verify username, password, or private key path/permissions (`chmod 600`), or switch auth method in Host settings",
    );
  }

  // 8. SSH network / timeout / refused
  if (
    /connection refused|连接超时|timed out|no route to host|network is unreachable|dns|failed to lookup/i.test(
      msg,
    )
  ) {
    return make(
      "ssh_network",
      "无法建立网络连接",
      "核对主机地址、端口、安全组/防火墙及跳板机配置，确认目标主机在线",
      "Unable to establish network connection",
      "Verify host address, port, firewall rules, and jump-host configuration",
    );
  }

  return {
    category: "unknown",
    cause: msg,
    nextStep: "",
    formatted: msg,
  };
}
