<p align="center">
  <img src="assets/roxi-fox.png" alt="Roxi 小狐狸" width="104" height="104">
</p>

<h1 align="center">Roxi</h1>

<p align="center">Windows 和 Android 上的规则分流客户端</p>

<p align="center"><a href="https://github.com/Zsnd/Roxi/releases/latest">下载最新版本</a></p>

Roxi 可以把不同应用和网站的连接送往直连或代理出口。两端都支持手填服务器、粘贴链接或导入客户端 YAML。当前支持一个 **Hysteria 2（HY2）** 节点，暂不支持其他远程代理协议或订阅。

## 选择安装包

| 平台 | 下载文件 | 接管方式 |
| --- | --- | --- |
| Windows 11 x64 | `-windows-x64-setup.exe` 安装版，或 `-windows-x64.zip` 便携版 | 默认系统代理。TUN 为实验选项，需要管理员权限 |
| Android 10 及以上 ARM64 | `-android-arm64.apk` | 系统 VPN，首次连接由用户授权 |

Windows 便携版需要完整解压，保留 `Roxi.exe` 旁的 `runtime`。Android 1.0.0 起使用正式签名，无法直接覆盖旧开发签名版。卸载会清除本机数据。

## 日常使用

- 在首页导入节点，选择「按规则」并启动。也可以切换到「全局代理」或「全部直连」。
- 优先保护本机和内网，再匹配手动规则和七份自动更新的远程规则。可按域名、通配符、IP 网段和应用设置出口。
- 只有未命中的合格 TCP 连接才参与自适应分流。分别比较网页等待和下载速度，在后续新连接上复核。已有下载保持原出口。
- 按实际出口统计本次、本月和累计流量。连接列表支持按应用、目标、协议和出口筛选。

系统代理只覆盖遵循系统设置的应用。直连试用会让目标看到本机公网 IP。必须经代理访问的目标请明确添加代理规则。当前没有系统级断网保护。

## 仓库结构

| 目录 | 内容 |
| --- | --- |
| [src/](src/) | Windows 桌面界面、会话、系统代理、TUN 和安装更新 |
| [android/](android/) | Android 应用、VPN 前台服务、Kotlin 界面及 JNI 适配 |
| [crates/roxi-routing/](crates/roxi-routing/) | 双端共用的 Rust 地址检查、分流决策和直连记忆 |
| [core/](core/) | 双端共用的 Mihomo 修改、出口计量与 Go 回归测试 |
| [scripts/](scripts/) | 原生库构建、打包和验收脚本 |
| [assets/](assets/) · [tests/fixtures/](tests/fixtures/) | 图标与不含个人节点的测试样本 |
| [docs/](docs/) | 操作说明、验收范围和开发资料 |

网络转发基于 [MetaCubeX/mihomo](https://github.com/MetaCubeX/mihomo)，远程规则来自 [meta-rules-dat](https://github.com/MetaCubeX/meta-rules-dat)，Windows TUN 使用 [Wintun](https://www.wintun.net/)。各上游组件按其原许可分发。
