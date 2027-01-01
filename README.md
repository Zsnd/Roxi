<p align="center">
  <img src="assets/roxi-fox-256.png" alt="Roxi 小狐狸" width="104" height="104">
</p>

<h1 align="center">Roxi</h1>

<p align="center">按网站、IP 和应用选择直连或代理的 Hysteria 2 客户端</p>

<p align="center">
  <strong>v1.3.0</strong> ·
  <a href="https://github.com/Zsnd/Roxi/releases/download/v1.3.0/Roxi-1.3.0-windows-x64-setup.exe">Windows 安装版</a> ·
  <a href="https://github.com/Zsnd/Roxi/releases/download/v1.3.0/Roxi-1.3.0-windows-x64.zip">Windows 便携版</a> ·
  <a href="https://github.com/Zsnd/Roxi/releases/download/v1.3.0/Roxi-1.3.0-android-arm64.apk">Android APK</a> ·
  <a href="https://github.com/Zsnd/Roxi/releases/latest">最新版本与校验文件</a>
</p>

**快速开始**　在首页导入一个 Hysteria 2（HY2）节点，保留「按规则」，点「保存并启动」。Windows 默认使用系统代理，Android 首次连接需确认系统 VPN 授权。

## 功能清单

| 两端通用 | 支持内容 |
| --- | --- |
| 节点配置 | 手动填写、粘贴 `hy2://` 或 `hysteria2://` 链接、导入客户端 YAML |
| 备用服务器 | 本机最多保存 32 台，手动切换或开启故障自动切换，切换成功后提醒 |
| 分流模式 | 按规则、全局代理、全部直连 |
| 手动规则 | 精确域名、通配符、域名后缀、单个 IP、CIDR 网段、应用 |
| 远程规则 | 内置八份 [meta-rules-dat](https://github.com/MetaCubeX/meta-rules-dat) 规则，每日检查或手动更新，校验失败保留旧版 |
| 自适应分流（实验） | 自动评估未命中的 TCP 连接，记住直连选择，持续低速时复核 |
| 延迟检测 | 节点 Ping 测到服务器的往返时间，出口请求测经 HY2 访问测试网站的耗时 |
| 连接恢复 | 独立验证新连接，原连接失效且新连接认证成功时自动切换 |
| 连接查询 | 查看活跃连接、短连接、拨号失败类别和耗时，连续相同失败合并显示 |
| 分流预演 | 按规则运行时，输入域名即可查看候选规则及首个命中，不解析域名、不访问目标 |
| 故障诊断 | 分阶段查看节点、DNS 和代理出口结果，预览最近的脱敏事件 |
| 流量统计 | 分开统计代理和直连，查看本次、本月和累计用量 |

| 平台差异 | Windows 11 x64 | Android 10 及以上 ARM64 |
| --- | --- | --- |
| 流量接管 | 系统代理，或需管理员权限的 TUN（实验） | 系统 VPN，前台服务保持连接 |
| 扫码导入 | 不支持 | 相机离线识别 HY2 链接，核对后保存 |
| 本地代理 | HTTP 和 SOCKS5 共用 `127.0.0.1:5678`，停止后可改端口 | 不提供本地代理端口 |
| 按应用分流 | 程序路径或进程名 | 应用包名 |
| 自适应评估 | 仅在确认非计量的网络上评估 | 包括蜂窝网络，重新联网后复核 |
| 连接详情 | 可筛选活跃连接、复制路径、修改域名出口 | 可查看应用包名和连接状态 |
| 启动与退出 | 关闭到托盘，可随用户登录启动，系统代理附带独立恢复进程 | 默认手动启停，可选在升级、重启或进程回收后恢复 VPN |
| 数据保护 | Windows DPAPI，支持同机同账户配置备份和恢复 | Android Keystore，数据保存在应用私有目录 |
| 软件更新 | 内置发布者公钥验证更新，支持一键更新重启 | 下载同签名的新 APK 覆盖安装 |

每次使用一台 HY2 服务器。「自动切换」默认关闭。开启后，运行中连续两次检测到当前连接和同一台服务器的新连接都失败，才会依次验证备用服务器。第一台认证成功的备用服务器成为当前服务器，原服务器保留为备用。不会因原服务器恢复而自动切回。Android 需同时启用「主动探测」。

## 哪些连接会走代理？

**接管**决定哪些连接进入 Roxi。Windows 系统代理只覆盖遵循该设置的应用。需要接管其他程序或 UDP 时可选实验性的 TUN。「全部直连」仍会接管流量，关闭代理开关才会解除接管。

**按规则**依次检查本机与内网保护、手动规则、远程规则。远程规则先匹配 Google 域名并走代理，再判断国内域名直连，使 Google Play 获取下载地址和下载应用时使用同一出口。都未命中时默认走 HY2，只有符合条件的 TCP 连接才会自动评估直连。Roxi 分别比较网页等待时间和下载速度，后续新连接可以换路，正在进行的下载保持原出口。

直连试用会让目标看到你的公网 IP。必须走代理的目标请添加手动代理规则。Roxi 没有系统级断网保护。

## 安装注意事项

- **Windows**　便携版需完整解压并保留 `runtime`。安装包未使用 Authenticode 签名，请对照发布页的 SHA-256 校验文件。
- **Android**　从 1.0.0 起使用正式签名，无法覆盖旧开发签名版。卸载会清除本机数据，请先保存原始节点配置和手动规则。

## 源码目录

| 目录 | 内容 |
| --- | --- |
| [src/](src/) | Windows 桌面界面、系统代理、TUN、安装与更新 |
| [android/](android/) | Android 界面、VPN 服务和 JNI 适配 |
| [core/](core/) | Windows 和 Android 共用的 Go 自适应分流、直连记忆、出口计量与 [Mihomo](https://github.com/MetaCubeX/mihomo) 内核修改 |
| [crates/roxi-routing/](crates/roxi-routing/) | Windows 的地址校验和控制接口数据类型，以及仅供测试的旧算法 |
| [scripts/](scripts/) | 构建、打包和验收脚本 |
| [docs/](docs/) | Windows 使用说明、开发资料和验收范围 |

Windows TUN 使用 [Wintun](https://www.wintun.net/)。各上游组件按原许可分发。
