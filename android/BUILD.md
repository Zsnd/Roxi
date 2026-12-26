# Roxi Android 0.6.0 构建说明

当前目标为 Android 10 及以上的 ARM64 手机。应用 ID 为 `dev.roxi.app`，版本号为 `0.6.0`，版本代码为 `600`。应用通过 Android 的 `VpnService` 接管流量。

**这是个人测试包。** [app/build.gradle](app/build.gradle) 中的 release 构建关闭调试，使用本机的 Android 开发密钥签名。后续覆盖安装请沿用同一密钥。脚本验证 APK 自身的签名并打印证书指纹，不会把证书指纹与某个公开发行密钥比对。请勿将本机密钥或个人服务器配置加入仓库。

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

首次构建先安装 Rust 的 Android 编译目标，再运行打包脚本。

```powershell
rustup target add aarch64-linux-android
pwsh -NoProfile -File .\scripts\package-android.ps1
```

[打包脚本](../scripts/package-android.ps1) 按以下顺序执行。

1. 校验七份内置 MRS 规则。优先使用 Android 资源或已有的 `runtime` 快照，缺少时从固定提交下载并比对 SHA-256。生成 `assets/rules` 和 `assets/licenses`，不改动 Windows 客户端和代理设置。
2. 运行 Rust 分流集成测试，调用 [build-android-rust.ps1](../scripts/build-android-rust.ps1) 编译 `libroxi_adaptive.so`。调用 [build-android-core.ps1](../scripts/build-android-core.ps1) 运行 Go 测试并编译 `libroxi.so`。两个库放在 `android/app/src/main/jniLibs/arm64-v8a/`。
3. 运行 `:app:testDebugUnitTest` 和 `:app:assembleRelease`。Gradle 的原始输出位于 `android/app/build/outputs/apk/release/app-release.apk`。
4. 使用 SDK 的 apksigner、aapt2、zipalign 及 NDK 的 llvm-readelf 验证签名、包名、版本、不可调试标志、ZIP 对齐、资源内容和 APK 内各库的 ARM64 架构及 16 KiB 页兼容性。验证通过后复制至 `dist/Roxi-0.6.0-android-arm64.apk`，同时生成 `dist/Roxi-0.6.0-android-arm64.apk.sha256`。

脚本不会安装 APK 或操作手机。可以用以下命令复核交付文件。

```powershell
$apk = '.\dist\Roxi-0.6.0-android-arm64.apk'
$expected = (Get-Content -LiteralPath "$apk.sha256" -Raw).Split(' ')[0]
if ((Get-FileHash -LiteralPath $apk -Algorithm SHA256).Hash -ne $expected) {
    throw 'APK SHA-256 mismatch'
}
```

## 增量构建和排查

只改动 Kotlin、界面或资源时，可以保留本地两个已编译的 JNI 库。此选项跳过 Rust、Go 编译及其测试，仍执行 Gradle 单测、APK 构建和完整的成品验证，因此仍需要 NDK 的 llvm-readelf。改动共享 Rust 逻辑、Go 内核或 JNI 接口后请重新完整构建。

```powershell
.\scripts\package-android.ps1 -SkipNative
```

进入 Android Studio 前可以单独准备资源并编译两个原生库。打开 `android/` 目录即可同步 Gradle 工程。

```powershell
.\scripts\package-android.ps1 -PrepareOnly
pwsh -NoProfile -File .\scripts\build-android-rust.ps1
pwsh -NoProfile -File .\scripts\build-android-core.ps1
```

如果已安装相同版本的 Gradle，可用 `-Gradle` 指定可执行文件。已有完整 Gradle 缓存时可传 `-GradleArgs @('--offline')`。该选项只传给 Gradle，资源及原生构建仍会检查自身的缓存。

## 依赖、来源与许可

- **网络内核**使用 [Mihomo v1.19.36](https://github.com/MetaCubeX/mihomo/tree/v1.19.36)。构建脚本先应用 [core](../core/) 中的改动，再叠加 [android/native/go](native/go/) 的 VpnService、JNI 和本地控制接口，编译版本标记为 `v1.19.36-roxi.3`。使用 `with_gvisor,cmfa` 构建标签和上游 Go 模块锁定信息。许可见 [core/LICENSE](../core/LICENSE)。
- **内置规则**取自 [meta-rules-dat 固定快照](https://github.com/MetaCubeX/meta-rules-dat/tree/8b7549438a0fcd7d7c925b1d7fc0351402774eb6)，包含国内域名、微软国内、苹果国内、GFW、OpenAI、GitHub 和中国 IP。对应的[上游许可](https://github.com/MetaCubeX/meta-rules-dat/blob/1c2632157e3aa3e80c66d0ac74a9bc620a61e18d/LICENSE)和 Mihomo 许可都是 GPL v3 文本，SHA-256 一致。脚本校验文本后分别写入 APK 的 `assets/licenses/Mihomo-LICENSE.txt` 和 `Rules-LICENSE.txt`，并写入 `SOURCES.txt` 标明版本及来源。
- **自适应分流**通过 [Rust JNI 库](native/rust/) 复用仓库的 [adaptive.rs](../src/adaptive.rs)、[memory.rs](../src/adaptive/memory.rs) 和 [model.rs](../src/model.rs)。依赖版本由 [Cargo.lock](native/rust/Cargo.lock) 锁定，可在 `android/native/rust` 运行 `cargo metadata --locked --format-version 1` 检查依赖的许可证字段。
- **Android 应用**使用 AndroidX Activity、Compose、Material 3 和 SnakeYAML。JUnit 与 org.json 用于主机测试。直接依赖版本见 [app/build.gradle](app/build.gradle)，进入 `android` 后可运行 `.\gradlew.bat :app:dependencies --configuration releaseRuntimeClasspath` 查看运行时依赖树。

当前脚本仅产出本地测试 APK 和校验文件。对外分发前请核对各项依赖的许可与署名，准备对应版本的完整源码、修改内容和构建说明，并使用正式签名方案。
