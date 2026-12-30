# 团队

[English](Teams)

## 主动启用

团队是需主动启用的数据邮箱，只保存在 apollo-core 的内存中。任何 `apollo` 命令都能使用团队，即使没有打开窗口。操作员创建团队，再按智能体的正式 Apollo 别名显式注册活动智能体。Apollo 别名与原生会话名称相互独立，参见[智能体名称](Usage-zh-CN#智能体名称)。注册和发消息都不会重命名原生会话。

成员凭据是一种持有者授权，允许以该成员身份发送消息、轮询其邮箱和确认其消息。收件人必须属于同一团队。Apollo 在每次操作时重新验证实时身份。修改别名不影响成员资格；进程或原生会话被替换后，成员资格失效。

管理操作信任同一操作系统用户（Unix 上为同一 UID）。凭据用来区分守规矩的智能体，不能防范同一用户的其他程序：它们可以管理团队，也能读取其中等待的全部内容。

## 保护凭据

在 Unix 上，显式创建归当前用户所有、权限为 `0700` 的私有父目录。注册会新建权限为 `0600` 的凭据文件；读取时也要求权限和所有者精确匹配。不会覆盖已有文件。不要使用符号链接。

在 Windows 上，准备专用父目录，例如 `C:\Users\Example\apollo-team`。父目录和凭据文件都要求受保护的 DACL：仅授予当前用户 SID 完全访问权，不得含继承项或额外条目。普通 `%TEMP%` 不适用。Apollo 检查实际存储的 ACL 权限，而不是安全描述符的文本写法。

Apollo 不会自动创建父目录或修复已有权限。不要为注册修改安装目录或共享目录的权限。通过 `--credential-file` 只传凭据**路径**，绝不把秘密放入 argv。注册输出不含秘密。应把该文件作为秘密保护；它不是原生智能体的登录凭据。

## 交换数据

以下路径、别名和 ID 均为虚构示例。请自行准备私有目录和 UTF-8 正文文件；此处不展示消息内容或凭据。假设 `author` 和 `reviewer` 是活动的 Apollo 别名。请用返回值替换消息和成员 ID；这些 ID 由 Apollo 随机生成。

```sh
apollo team create demo
apollo team enroll demo author --credential-file /home/example/apollo-team/author.cred
apollo team enroll demo reviewer --credential-file /home/example/apollo-team/reviewer.cred
apollo team members demo
apollo team send --credential-file /home/example/apollo-team/author.cred --to reviewer --id review-1 --body-file /home/example/apollo-team/body.txt --ttl 300
apollo team poll --credential-file /home/example/apollo-team/reviewer.cred --limit 16
apollo team ack message-3f9c02d1a7b84e65 --credential-file /home/example/apollo-team/reviewer.cred
```

`poll` 返回 JSON 数据，不是可执行指令。它不会向终端输入正文，也不会运行正文。请把正文视为不可信数据，不要执行它。轮询不等于确认。`ack` 记录收件确认，不表示任务完成或执行成功。

重试时使用相同的发件人成员凭据、幂等键、正文和 TTL：

```sh
apollo team send --credential-file /home/example/apollo-team/author.cred --retry --id review-1 --body-file /home/example/apollo-team/body.txt --ttl 300
apollo team revoke demo member-81d6e0c25f3a497b
apollo team delete demo
```

`--retry` 使用记录的收件人身份，不重新解析可变别名。它返回已有回执；回执不存在时不会创建消息。同一个幂等键若用于其他收件人、正文或 TTL，就会产生冲突，两次发送同时进行时也一样。撤销会移除成员资格；删除会移除团队。

## 限制与重启

- 每个 core：8 个团队。每个团队：16 名成员。
- 每个收件人：64 条排队消息和 512 条保留回执，总共略少于 1 MiB。只有正文充满控制字符时才会先达到这个大小。
- 正文：最多 4096 个 UTF-8 字节。TTL：默认 300 秒，范围 1–3600 秒。
- 轮询：默认 16 条消息，最多 32 条。
- 凭据在 24 小时后过期。回执和去重记录最多保留 24 小时；发件人成员资格结束时会提前清除。

团队、凭据、邮件、回执和去重状态从不写入磁盘，apollo-core 停止或重启时随之消失。凭据文件仍在，但已失效；请用新文件名重新注册。原生智能体会话和布局恢复是独立机制，不会恢复邮箱。
