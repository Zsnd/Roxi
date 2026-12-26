<p align="center">
  <img src="assets/roxi-fox.png" alt="Roxi 小狐狸" width="104" height="104">
</p>

<h1 align="center">Roxi</h1>

<p align="center">Windows 11 x64 的 Hysteria 2 桌面客户端 · v1.0.0 候选版</p>

<p align="center">
  <a href="docs/USAGE.md">使用说明</a> ·
  <a href="docs/DEVELOPMENT.md">构建与测试</a> ·
  <a href="docs/FEATURES.md">功能清单</a> ·
  <a href="docs/ADAPTIVE_EVIDENCE.md">自适应分流</a> ·
  <a href="android/README.md">Android 0.5.2 测试版</a>
</p>

Roxi 用 Rust 实现桌面界面和会话管理，网络转发由独立的 [Mihomo 内核](core/README.md)完成。导入单个 Hysteria 2 节点后，可以在首页启停代理、切换系统代理与 TUN，并查看代理和直连各自的流量。

## 开始使用

1. 从 [GitHub Releases](https://github.com/Zsnd/Roxi/releases) 下载安装包，或解压完整便携包。保留 `Roxi.exe` 旁边的 `runtime` 目录。如果下载的是仓库源码，请先[构建便携包](docs/DEVELOPMENT.md)。
2. 打开 `Roxi.exe`，导入 YAML、粘贴分享链接或手动填写服务器。
3. 选择「保存并启动」。默认使用「系统代理」和「按规则」。需要接管 UDP 或忽略系统代理的应用时，可以选择需要管理员权限的 TUN。

**从 RouteX 升级**　请先从托盘退出旧版，再打开 Roxi。首次启动自动迁移同一 Windows 用户的配置、规则、直连记忆、累计和本月流量。旧目录保留为备份，不会反复导入已有的 Roxi 数据。[升级说明](docs/USAGE.md#从-routex-升级)

## 更新与维护

在「设置 → 更新与维护」检查新版、备份或恢复配置、预览并导出脱敏诊断。程序由用户确认更新，分流规则仍按日自动更新。备份限本机当前 Windows 账户恢复。详见[安装、升级与卸载](docs/USAGE.md#安装升级与卸载)。

## 连接和分流

- **规则优先**　先保护本机和内网，再匹配手动规则和七份远程规则。支持域名通配符、IP 网段和应用规则。远程规则按整组更新，校验失败时保留上一版。
- **自适应分流（实验）**　只评估规则未命中的合格 TCP 连接。已确认的直连可长期保留。遇到持续低速时，利用后续新连接比较下载速度，现有下载保持原出口。
- **流量和连接**　按实际出口统计本次、本月和累计流量。可按应用、目标、协议和出口筛选最近连接。
- **托盘和启动**　关闭窗口收进托盘。开机启动在用户登录后生效，手动打开和随登录启动都会尝试恢复上次的启停状态。

直连试用可能向本地网络暴露目标域名，并让目标看到本机公网 IP。必须经过代理的目标请明确添加代理规则。TUN 会调整路由和 DNS，目前没有系统级断网保护。更多行为见[使用说明](docs/USAGE.md)和[术语](docs/GLOSSARY.md)。

## 开发

在装有 Rust MSVC、Windows SDK、Visual Studio C++ 生成工具和 PowerShell 7 的 Windows x64 环境中运行以下命令。

```powershell
git clone https://github.com/Zsnd/Roxi.git
Set-Location Roxi
pwsh -NoProfile -File scripts/package.ps1
```

脚本会准备并校验运行资源，构建客户端，执行桌面自检并在 `dist/` 生成便携 ZIP、离线安装程序和各自的 SHA-256 校验文件。首次构建需要网络。

| 路径 | 内容 |
|---|---|
| [src](src/) | Rust 桌面客户端、会话、规则、持久化和 Windows 集成 |
| [core](core/) | 对固定版本 Mihomo 的 Go 修改及回归测试 |
| [scripts](scripts/) | 内核构建、运行资源校验和打包 |
| [assets](assets/) | 狐狸图标及生成说明 |
| [tests/fixtures](tests/fixtures/) | 测试证书和回环流量样本 |
| [docs](docs/) | 使用、架构、构建、功能和选路说明 |

## 上游项目

网络核心基于 [MetaCubeX/mihomo](https://github.com/MetaCubeX/mihomo)，修改说明和原许可见 [core/README.md](core/README.md) 与 [core/LICENSE](core/LICENSE)。远程规则使用 [meta-rules-dat](https://github.com/MetaCubeX/meta-rules-dat)，TUN 使用 [Wintun](https://www.wintun.net/)。便携包的 `runtime` 目录包含版本来源、第三方许可和配套内核源码。
