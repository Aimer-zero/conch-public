// 终端提示符行：user@host:~$ <命令>——user 绿 / @host 青 / 路径蓝 / 命令白
// UserLine 供 user 消息与 OutputBlock 命令行复用
interface Props {
  /** 主机标签（Tab.title） */
  host: string;
  /** 命令或用户输入原文 */
  text: string;
  /** 提示符用户段；本地/远程统一展示为 user（Tab 未携带用户名） */
  user?: string;
  path?: string;
}

export function UserLine({ host, text, user = "user", path = "~" }: Props) {
  return (
    <div className="font-mono text-[13px] leading-relaxed break-all">
      <span className="text-ok">{user}</span>
      <span className="text-weak">@</span>
      <span className="text-accent">{host}</span>
      <span className="text-weak">:</span>
      <span className="text-warn">{path}</span>
      <span className="text-weak">$ </span>
      <span className="text-neutral-100">{text}</span>
    </div>
  );
}
