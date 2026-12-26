# 开发与构建

Roxi 面向 Windows 11 x64。使用 Rust MSVC 工具链、Visual Studio C++ 生成工具、Windows SDK、PowerShell 7 和系统自带的 `tar.exe`。在仓库根目录运行以下命令。首次准备会下载上游源码、Go 工具链、Go 模块、Wintun 和规则快照。

## 构建

```powershell
pwsh -NoProfile -File scripts/prepare-core.ps1
cargo run --locked --bin Roxi
```

普通运行会打开当前用户的 Roxi 数据目录。只想验证构建时，请使用下方打包命令。打包自检在临时目录中运行，不会导入当前用户配置。

```powershell
pwsh -NoProfile -File scripts/package.ps1
```

发布目录、便携 ZIP、离线安装 EXE 和 SHA-256 校验文件生成在 `dist/`。分发完整目录，保留 `runtime` 中的核心、源码、许可证和规则。仅复制 `target/release/Roxi.exe` 无法独立运行。

## 代码结构

| 模块 | 责任 |
|---|---|
| [main.rs](../src/main.rs) · [profile.rs](../src/profile.rs) | 启动、实例互斥、旧版迁移、窗口事件和恢复连接 |
| [ui](../src/ui/) · [tray.rs](../src/tray.rs) · [mark.rs](../src/mark.rs) | CPUI 界面、托盘菜单、窗口图标和显示器缩放 |
| [model.rs](../src/model.rs) · [import.rs](../src/import.rs) | 设置校验、规则排序、单节点链接与 YAML |
| [controller](../src/controller/) · [session.rs](../src/session.rs) | 后台连接、撤销、启停、热更新、网络恢复和状态通知 |
| [engine](../src/engine/) | 核心进程、配置生成、带认证的本地控制接口、规则版本和校验 |
| [platform](../src/platform/) | Windows 代理、TUN、网络监测、提权和登录启动项 |
| [storage.rs](../src/storage.rs) · [traffic.rs](../src/traffic.rs) | DPAPI 保护的用户数据与分出口流量统计 |
| [adaptive](../src/adaptive/) · [core](../core/) | Rust 比较样本和保存选择。Go 在最终规则匹配处采样并执行决定 |
| [update](../src/update/) | 检查 GitHub 正式版、校验包和版本、替换及失败回退 |
| [installer](../src/installer/) | 当前用户安装、快捷方式、卸载登记及移除 |
| [maintenance](../src/maintenance/) | 诊断预览、受 Windows 账户保护的配置备份与恢复 |

`src/<模块>.rs` 为模块入口。实现较长时，子模块与测试位于同名子目录。可复用的静态样本放在 [tests/fixtures](../tests/fixtures/)。运行资源缓存、构建输出和本地测试记录不进入仓库。

## 迁移与恢复

旧版和新版使用各自的用户数据目录。新版检测到旧目录时，先持有旧版实例锁，再把允许迁移的文件复制到同一磁盘的临时目录，完成后一次性发布。已存在且非空的新目录优先。不会迁移运行中的临时会话。启动失败时不清空旧档案。

`settings.dpapi` 保存节点、开关和手动规则。`traffic-v1.dpapi` 保存累计、本月及出口分项。直连记忆、待写记录和待恢复的网络状态分别存放。迁移保持加密文件字节不变，使用原 Windows 用户上下文解密。请勿将个人配置、真实分享链接、私钥、流量或调试输出提交到 Git。

## 验证

先准备运行资源，再执行以下本地检查。

```powershell
cargo fmt --all -- --check
cargo clippy --release --locked --all-targets -- -D warnings
cargo test --release --locked -- --include-ignored --skip live_tests --skip real_update_validates --test-threads=1
pwsh -NoProfile -File scripts/test-core-source.ps1
```

本地集成测试覆盖临时 HY2 服务、TLS 证书、TCP 和 UDP 回环、规则解析、同步与回退、桌面窗口和持久化。窗口和托盘的完整自检由打包脚本触发。真实 UAC、系统代理写入、网卡接管及多 VPN 共存需在隔离的 Windows 环境中验证。

- 官方规则下载联调需要网络，运行 `cargo test --release --locked real_update_validates -- --ignored --test-threads=1`。
- 真实节点联调会发出联网请求。获得授权后，将进程级环境变量 `ROXI_TEST_YAML` 指向本机客户端配置，再运行 `cargo test --release --locked live_tests::verify_real_outbound -- --ignored`。可选的 `ROXI_TEST_CERT_SHA256` 只用于未预设证书指纹的测试配置。若要单独验证使用节点主机名作为 SNI 的情况，可显式设置 `ROXI_TEST_HOST_SNI=1`，测试保留证书校验且不改写 YAML。
- 内核通过 [scripts/build-core.ps1](../scripts/build-core.ps1) 从固定版本上游源码重建。变更内核后，应同步核对发布脚本及客户端中的版本和校验值。重建步骤与本地下载测试见[内核说明](../core/README.md)。

### 发布验收

```powershell
cargo test --release --locked fifty_clean_restarts -- --ignored --nocapture
pwsh -NoProfile -File scripts/test-installer.ps1 -Setup .\dist\Roxi-1.0.0-rc.1-windows-x64-setup.exe
pwsh -NoProfile -File scripts/test-stability.ps1 -Exe .\dist\Roxi-1.0.0-rc.1-windows-x64\Roxi.exe -Seconds 28800
```

启停测试逐次确认核心进程和两个 TCP 监听端口已释放。耐久测试使用临时配置，仅启用本机监听和桌面统计采样，默认每分钟在 `.tools/soak-*/` 写入 `samples.csv` 和 `status.json`。检查报告中的程序及核心哈希、总时长、内存趋势、句柄、退出码、代理状态和端口回收。此测试不会接管系统网络。正式发布前还需在隔离的 Windows 系统实测安装、升级回退、运行中卸载保护和 F20–F23。正式版使用 `v主版本.次版本.修订号` 标签，上传 ZIP、安装 EXE 和两份同名 `.sha256` 文件。

## 上游与参考

[Hysteria 2 URI](https://v2.hysteria.network/docs/developers/URI-Scheme/) · [Mihomo](https://github.com/MetaCubeX/mihomo) · [meta-rules-dat](https://github.com/MetaCubeX/meta-rules-dat) · [Wintun](https://www.wintun.net/)

桌面客户端的早期设计参考了 [Pure Clash](https://github.com/prime-zt/pure-clash)、[HyRoute](https://github.com/lardan099/HyRoute) 和 [Mistgate](https://github.com/Mistgate/mistgate-client)。自适应分流的参考材料与适用边界见[选路依据](ADAPTIVE_EVIDENCE.md)。
