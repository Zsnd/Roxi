# 覆盖升级验收

## Windows

把独立核对过的上一版本 ZIP 放在 `dist`。在仓库根目录用 PowerShell 7 构建并签署待测版本，将上一版本的可信 SHA-256 传给脚本。

```powershell
./scripts/package.ps1 -SignUpdate
$previousHash = Read-Host '输入已独立核对的旧版 ZIP SHA-256'
./scripts/test-windows-upgrade.ps1 -PreviousVersion 1.1.2 -PreviousSha256 $previousHash
```

脚本分别校验旧包摘要和新包发布者签名，解包到临时目录，依次执行旧版、新版和替换后的自检。在提交安装结果时模拟失败，核对旧版文件与用户标记，再完整运行一次成功路径。它不改用户的现有安装。真实系统代理回收和 UAC 验收另见[网络恢复](WINDOWS_RECOVERY.md)。

双端 Play 回放分别在 `src/engine/tests.rs` 与 `android/native/go/cmd/roxi/play_download_test.go`。使用本地中继和临时下载服务，检验调度、下载和国内对照请求的实际出口及结束记录。无需登录账号、下载第三方应用或接管系统网络。

## Android

在仓库根目录使用 PowerShell 7、JDK 17、Android SDK Platform Tools 与 Build Tools 36.0.0。只连接一台已授权的测试手机，切换到主用户。手机需已安装正式签名的旧版 `dev.roxi.app`。脚本只支持单个 base APK，遇到分包、调试签名、版本相同或降级时停止。

先准备与当前源码版本对应的发布 APK 和同名 `.apk.sha256`。脚本从 [Cargo.toml](../../Cargo.toml) 和 [Gradle](../../android/app/build.gradle) 读取版本名和版本号，默认检查 `dist/Roxi-1.2.0-android-arm64.apk`。可用 `-Apk` 指定文件，或用 `-ExpectedSha256` 提供已独立核对的 64 位十六进制摘要。SDK 路径可通过 `-Sdk` 指定。

### 只读预检

```powershell
$serial = Read-Host '输入唯一已连接测试手机的序列号'
pwsh -NoProfile -File scripts/test-android-upgrade.ps1 -Serial $serial
```

核对目标 APK 摘要、包名、版本和签名。脚本读取手机安装状态，将已安装的 base APK 拉到临时目录，分别用 aapt2 和 apksigner 检查清单与签名。两份 APK 都必须由[项目发布证书](../../android/release-cert.sha256)单独签署。读取 UID、首次安装时间和 Tunnel 服务记录，默认不执行安装。

### 获得真机覆盖安装授权后

覆盖安装可能中断现有 VPN。选择允许短时断网的时间，先记录需要手动核对的设置。确认要在同一台测试手机上升级后执行以下命令。

```powershell
pwsh -NoProfile -File scripts/test-android-upgrade.ps1 -Serial $serial -Install
```

脚本重做预检后才执行一次 `adb -s … install -r --user 0 …`。成功后重新读取手机实际安装包，核对 SHA-256、包名、发布签名和目标版本，并要求 UID 与首次安装时间保持不变。失败时立即报错，不卸载、不清空数据、不降级，不操作 UI 或 VPN。安装后校验失败时可能已经升级，先确认实际状态再处理。

脚本输出版本和是否发现 Tunnel 服务记录，不输出设备序列号、UID、首次安装时间或完整系统日志。临时 APK 在结束时移除。服务记录只能表明系统中存在对应服务，不能证明 VPN 已连通。UID 和首次安装时间连续也不能证明全部配置已保留。请在手机上核对节点、规则和选项，按升级前状态手动恢复 VPN 并验证实际连通性。
