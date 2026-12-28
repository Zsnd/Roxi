# Roxi Android 1.1.0 构建说明

当前目标为 Android 10 及以上的 ARM64 手机。应用 ID 为 `dev.roxi.app`，对外版本号由 [根目录 Cargo.toml](../Cargo.toml) 的应用版本提供，1.1.0 的 `versionCode` 为 `10100`。应用通过 Android 的 `VpnService` 接管流量。

[Gradle](app/build.gradle) 生成不可调试的未签名 release 包。正式 APK 在 Gradle 外使用专用发布密钥签名，构建脚本核对唯一签名者的 [SHA-256 证书指纹](release-cert.sha256)。开发密钥仅供 debug 构建使用。

## 构建环境

在 Windows x64 上使用 PowerShell 7，从仓库根目录执行下文命令。构建前准备以下工具。

| 工具 | 版本和用途 |
| --- | --- |
| JDK | 17，供 Gradle 和 apksigner 使用 |
| Android SDK | 平台 `android-36.1`，Build Tools `36.0.0`，NDK `27.0.12077973`。目标 API 为 36，最低 API 为 29 |
| Rust | 当前稳定版，支持 2024 edition。Windows 主机测试使用 MSVC 工具链和 Visual Studio C++ Build Tools，交叉编译目标为 `aarch64-linux-android` |
| Go | [内核脚本](../scripts/build-android-core.ps1) 下载并校验 Go 1.26.12 和 Mihomo v1.19.36，使用 Windows 自带的 `tar.exe` 解压 |
| Gradle | 使用仓库 Wrapper 指定的 9.3.1，Android Gradle Plugin 9.1.1 和 Compose 编译插件 2.2.10 |

脚本依次查找 `ANDROID_HOME`、`ANDROID_SDK_ROOT` 和 `%LOCALAPPDATA%\Android\Sdk`。SDK 安装在其他目录时可传入 `-Sdk`。首次构建需要联网获取工具链、依赖和缺失的规则。请按本地 SDK 管理器提示完成对应组件安装及许可确认。

## 生成 APK

首次构建先安装 Rust 的 Android 编译目标，再运行打包脚本。1.1.0 新增规则、DNS 和暂停探测的 JNI 接口，必须重编 Go 内核。请按下面的命令完整构建，避免用 `-SkipNative` 复用旧库。正式 APK 的预检和真机覆盖升级见[验收说明](../docs/project/UPGRADE_TESTS.md)。

```powershell
rustup target add aarch64-linux-android
pwsh -NoProfile -File .\scripts\package-android.ps1 -Unsigned
```

普通开发者使用 `-Unsigned`，可自行对产物签名后在测试设备安装。该选项只生成未签名文件，不写入 `dist/`。维护者在配有正式密钥的 Windows 账户上去掉此选项。默认密钥目录是 `%USERPROFILE%\.android\Roxi`，可用 `-KeyDirectory` 指定仓库外的目录。目录内的 `release.p12` 使用别名 `roxi-release`，对应口令存为当前用户 DPAPI 保护的 `release-password.dpapi`。口令通过标准输入传给签名程序。请独立保管离线密钥及恢复口令，DPAPI 文件无法替代跨机器的密码备份。

[打包脚本](../scripts/package-android.ps1) 按以下顺序执行。

1. 校验八份内置 MRS 规则。优先使用 Android 资源或已有的 `runtime` 快照，缺少时从固定提交下载并比对 SHA-256。生成 `assets/rules` 和 `assets/licenses`，不改动 Windows 客户端和代理设置。
2. 运行共享分流库单元测试和 Rust JNI 集成测试，调用 [build-android-rust.ps1](../scripts/build-android-rust.ps1) 编译 `libroxi_adaptive.so`。调用 [build-android-core.ps1](../scripts/build-android-core.ps1) 运行 Go 测试并编译 `libroxi.so`。两个库放在 `android/app/src/main/jniLibs/arm64-v8a/`。
3. 运行 `:app:testDebugUnitTest` 和 `:app:assembleRelease`。Gradle 的原始输出位于 `android/app/build/outputs/apk/release/app-release-unsigned.apk`。
4. 正式构建先核对 ZIP 对齐，再用 apksigner 签名。使用 SDK 的 apksigner、aapt2、zipalign 及 NDK 的 llvm-readelf 验证签名、包名、版本、不可调试标志、ZIP 对齐、资源内容和 APK 内各库的 ARM64 架构及 16 KiB 页兼容性。验证通过后复制至 `dist/Roxi-1.1.0-android-arm64.apk`，同时生成 `dist/Roxi-1.1.0-android-arm64.apk.sha256`。

脚本不会安装 APK 或操作手机。可以用以下命令复核交付文件。

```powershell
$apk = '.\dist\Roxi-1.1.0-android-arm64.apk'
$expected = (Get-Content -LiteralPath "$apk.sha256" -Raw).Split(' ')[0]
if ((Get-FileHash -LiteralPath $apk -Algorithm SHA256).Hash -ne $expected) {
    throw 'APK SHA-256 mismatch'
}
```

## 增量构建和排查

只改动 Kotlin、界面或资源时，可以保留本地两个已编译的 JNI 库。此选项跳过 Rust、Go 编译及其测试，仍执行 Gradle 单测、APK 构建和对齐检查，签名与成品校验仅在正式构建中运行，因此仍需要 NDK 的 llvm-readelf。改动共享 Rust 逻辑、Go 内核或 JNI 接口后请重新完整构建。

```powershell
.\scripts\package-android.ps1 -SkipNative -Unsigned
```

进入 Android Studio 前可以单独准备资源并编译两个原生库。打开 `android/` 目录即可同步 Gradle 工程。

```powershell
.\scripts\package-android.ps1 -PrepareOnly
pwsh -NoProfile -File .\scripts\build-android-rust.ps1
pwsh -NoProfile -File .\scripts\build-android-core.ps1
```

如果已安装相同版本的 Gradle，可用 `-Gradle` 指定可执行文件。已有完整 Gradle 缓存时可传 `-GradleArgs @('--offline')`。该选项只传给 Gradle，资源及原生构建仍会检查自身的缓存。

## 依赖、来源与许可

- **网络内核**使用 [Mihomo v1.19.36](https://github.com/MetaCubeX/mihomo/tree/v1.19.36)。构建脚本先应用 [core](../core/) 中的改动，再叠加 [android/native/go](native/go/) 的 VpnService、JNI 和本地控制接口，编译版本标记为 `v1.19.36-roxi.5`。使用 `with_gvisor,cmfa` 构建标签和上游 Go 模块锁定信息。许可见 [core/LICENSE](../core/LICENSE)。
- **内置规则**取自 [meta-rules-dat 固定快照](https://github.com/MetaCubeX/meta-rules-dat/tree/8b7549438a0fcd7d7c925b1d7fc0351402774eb6)，包含 Google、国内域名、微软国内、苹果国内、GFW、OpenAI、GitHub 和中国 IP。对应的[上游许可](https://github.com/MetaCubeX/meta-rules-dat/blob/1c2632157e3aa3e80c66d0ac74a9bc620a61e18d/LICENSE)和 Mihomo 许可都是 GPL v3 文本，SHA-256 一致。脚本校验文本后分别写入 APK 的 `assets/licenses/Mihomo-LICENSE.txt` 和 `Rules-LICENSE.txt`，并写入 `SOURCES.txt` 标明版本及来源。
- **自适应分流**通过 [Rust JNI 库](native/rust/) 直接依赖 [roxi-routing](../crates/roxi-routing/)，由共享库完成地址校验、选路和记忆管理。依赖版本由 [Cargo.lock](native/rust/Cargo.lock) 锁定，可在 `android/native/rust` 运行 `cargo metadata --locked --format-version 1` 检查依赖的许可证字段。
- **Android 应用**使用 AndroidX Activity、Compose、Material 3 和 SnakeYAML。JUnit 与 org.json 用于主机测试。直接依赖版本见 [app/build.gradle](app/build.gradle)，进入 `android` 后可运行 `.\gradlew.bat :app:dependencies --configuration releaseRuntimeClasspath` 查看运行时依赖树。

对外分发时请核对各项依赖的许可与署名，保留对应版本的源码、修改内容和构建说明。签名密钥、口令和个人服务器配置严禁提交。
