# 共享分流库与 Windows 客户端开发

以下命令从仓库根目录运行。Windows 11 x64 构建使用 Rust MSVC 工具链、Visual Studio C++ 生成工具、Windows SDK、PowerShell 7 和系统自带的 `tar.exe`。Rust 需支持 2024 edition。

## 双端如何共享分流逻辑

两端在构建时把 [core](../../core/) 中的同一套 Go 代码应用到固定版本的 Mihomo。Windows 入口为 [src/main.rs](../../src/main.rs)，二进制名为 `Roxi`。[根 Cargo 工作区](../../Cargo.toml) 包含 Windows 程序包 `roxi` 和接口库 `roxi-routing`，共用根目录的 `Cargo.lock`。

| 代码 | 职责 |
| --- | --- |
| [Go 自适应分流](../../core/tunnel/roxi_step.go) | 从内核读取观测，比较传输样本，调度探测，决定何时试用、确认、回退及更新直连记忆 |
| [Go 规则匹配](../../core/tunnel/roxi_adaptive.go) | 在规则匹配和实际转发处采样，发布时再次校验代次、目标和地址，执行出口选择 |
| [Windows 控制器](../../src/controller/learning.rs) | 通过鉴权的本机 HTTP 接口调用分流引擎，校验网络、调度测量、发布结果并使用 DPAPI 保存记忆 |
| [Android JNI 桥接](../../android/native/go/cmd/roxi/) | 在进程内调用同一个 Go 引擎。VPN 生命周期、网络范围和加密存储由 Android 应用负责 |
| [roxi-routing](../../crates/roxi-routing/src/lib.rs) | Windows 的地址校验、存档校验和控制接口数据类型。原算法仅供回归对照，正式构建禁用 `reference` |

Windows 通过 `POST /proxies/HY2/route-step`，Android 通过 `Native.adaptiveStep` 提交会话代次和探测结果。分流引擎只使用内部流量样本，返回的提案由各端确认网络后另行发布。网络发生变化时，撤销旧代次并处理最后的撤销回执。

先准备下节的运行文件，再分别运行双端检查。Android 主机测试不生成 APK，完整 JNI 编译与打包见 [Android 构建](../../android/BUILD.md)。

```powershell
cargo fmt -p roxi-routing -- --check
cargo clippy -p roxi-routing --locked --all-targets -- -D warnings
cargo test -p roxi-routing --locked --release
pwsh -NoProfile -File scripts/build-core.ps1
pwsh -NoProfile -File scripts/build-android-core.ps1 -TestOnly
```

## 构建 Windows 客户端

首次准备会下载上游源码、Go 工具链、Go 模块、Wintun 和规则快照。

```powershell
pwsh -NoProfile -File scripts/prepare-core.ps1
cargo run --locked --bin Roxi
```

Windows 旧版更新器会校验压缩包的文件清单。打包前先准备八份 MRS，构建时将 Google 快照嵌入 `Roxi.exe`，其余七份仍放在 `runtime`。运行时八份规则从同一提交更新并整组校验。

普通运行会打开当前用户的 Roxi 数据目录。只想验证构建时，请使用下方打包命令。打包自检在临时目录中运行，不会导入当前用户配置。

```powershell
pwsh -NoProfile -File scripts/package.ps1
```

发布目录、便携 ZIP、离线安装 EXE 和 SHA-256 校验文件生成在 `dist/`。分发完整目录，保留 `runtime` 中的核心、源码、许可证和规则。仅复制 `target/release/Roxi.exe` 无法独立运行。

## Windows 模块

| 模块 | 责任 |
|---|---|
| [main.rs](../../src/main.rs) · [profile.rs](../../src/profile.rs) | 启动、实例互斥、旧版迁移、窗口事件和恢复连接 |
| [ui](../../src/ui/) · [tray.rs](../../src/tray.rs) · [mark.rs](../../src/mark.rs) | CPUI 界面、托盘菜单、窗口图标和显示器缩放 |
| [model.rs](../../src/model.rs) · [import.rs](../../src/import.rs) | 设置校验、规则排序、[单节点链接](https://v2.hysteria.network/docs/developers/URI-Scheme/)与 YAML |
| [controller](../../src/controller/) · [session.rs](../../src/session.rs) | 后台连接、撤销、启停、热更新、网络恢复和状态通知 |
| [engine](../../src/engine/) | 核心进程、配置生成、带认证的本地控制接口、规则版本和校验 |
| [platform](../../src/platform/) | Windows 代理、TUN、网络监测、提权和登录启动项 |
| [storage.rs](../../src/storage.rs) · [traffic.rs](../../src/traffic.rs) | DPAPI 保护的用户数据与分出口流量统计 |
| [update](../../src/update/) | 检查 GitHub 正式版、校验包和版本、替换及失败回退 |
| [installer](../../src/installer/) | 当前用户安装、快捷方式、卸载登记及移除 |
| [maintenance](../../src/maintenance/) | 诊断预览、受 Windows 账户保护的配置备份与恢复 |

### 图标与测试样本

- [小狐狸原图](../../assets/roxi-fox.png) 是为 Roxi 生成的透明图像。[build.rs](../../build.rs) 生成多尺寸 ICO 和 RGBA，窗口按显示器缩放比例加载图标，托盘按连接状态切换彩色与灰紫色。
- [test-ca.pem](../../tests/fixtures/test-ca.pem) 仅含测试证书的公开部分，用于验证解析、导入和保存。不要添加私钥。
- [loopback.json](../../tests/fixtures/loopback.json) 使用测试目标 `cdn.example.com` 和进程名 `sample.exe`。样本应可离线回放，不含真实节点或访问记录。

### 迁移与持久化

[profile.rs](../../src/profile.rs) 在新目录为空或不存在时持有旧版实例锁，按允许名单复制文件到同盘临时目录，再一次性迁入。保留加密文件原始字节和旧档案，跳过运行中的临时会话。

`settings.dpapi` 保存节点、开关和手动规则。`traffic-v1.dpapi` 保存累计、本月及出口分项。`adaptive-v1.dpapi` 保存直连记忆，暂存的 `adaptive-pending-v1.dpapi` 写入恢复后按版本合并。网络恢复记录单独保存。均使用原 Windows 用户上下文解密。

## Windows 与共享库联合验证

先准备运行资源，再执行以下本地检查。

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --release --locked --all-targets -- -D warnings
cargo test --workspace --release --locked -- --include-ignored --skip live_tests --skip real_update_validates --test-threads=1
pwsh -NoProfile -File scripts/test-core-source.ps1
```

桌面状态栏编译时直接嵌入 [Android 原画](../../android/app/src/main/res/drawable-nodpi/roxi_scenes.png)，无需 Android 工具链。运行 `cargo test --locked -p roxi ui::tests::render_desktop_views` 可用示例数据离屏验证页面。可将环境变量 `ROXI_DESIGN_DIR` 设为独立输出目录，保存 200% 缩放的 PNG。

本地集成测试覆盖临时 HY2 服务、TLS 证书、TCP 和 UDP 回环、规则解析、同步与回退、桌面窗口和持久化。安装和更新调用 `--self-test`，使用临时目录检查内核并离屏绘制首页。打包脚本另用 `--self-test --test-tray` 验证真实窗口的收起、最小化和唤回。真实 UAC、系统代理写入、网卡接管及多 VPN 共存需在隔离的 Windows 环境中验证。

- 官方规则下载联调需要网络，运行 `cargo test -p roxi --release --locked real_update_validates -- --ignored --test-threads=1`。
- 真实节点联调会发出联网请求。获得授权后，将进程级环境变量 `ROXI_TEST_YAML` 指向本机客户端配置，再运行 `cargo test -p roxi --release --locked live_tests::verify_real_outbound -- --ignored`。可选的 `ROXI_TEST_CERT_SHA256` 只用于未预设证书指纹的测试配置。若要单独验证使用节点主机名作为 SNI 的情况，可显式设置 `ROXI_TEST_HOST_SNI=1`，测试保留证书校验且不改写 YAML。
- 内核通过 [scripts/build-core.ps1](../../scripts/build-core.ps1) 从固定版本上游源码重建。变更内核后，应同步核对发布脚本及客户端中的版本和校验值。

### 发布验收

```powershell
cargo test -p roxi --release --locked fifty_clean_restarts -- --ignored --nocapture
pwsh -NoProfile -File scripts/test-installer.ps1 -Setup .\dist\Roxi-1.3.0-windows-x64-setup.exe
pwsh -NoProfile -File scripts/test-stability.ps1 -Exe .\dist\Roxi-1.3.0-windows-x64\Roxi.exe -Seconds 28800
```

启停测试逐次确认核心进程和两个 TCP 监听端口已释放。耐久测试使用临时配置，仅启用本机监听和桌面统计采样，默认每分钟在 `.tools/soak-*/` 写入 `samples.csv` 和 `status.json`。检查报告中的程序及核心哈希、总时长、内存趋势、句柄、退出码、代理状态和端口回收。此测试不会接管系统网络。干净系统安装、升级回退和运行中卸载保护应在隔离的 Windows 系统复核。

根目录 `Cargo.toml` 中 `roxi` 的版本是两端显示版本的来源。正式版标签为 `v主版本.次版本.修订号`。更新器只接受非草稿、非预发布的稳定版本，读取 `Roxi-版本号-windows-x64.zip` 和同名 `.sha256`、`.sig`。便携 ZIP 内文件名和目录层级也会被严格检查。安装版额外提供 `Roxi-版本号-windows-x64-setup.exe` 及其校验文件。脚本未配置 Windows Authenticode 代码签名。参见[发布者签名](../common/RELEASE.md)及[覆盖升级验收](UPGRADE_TESTS.md)。
