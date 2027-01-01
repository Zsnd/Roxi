# Roxi 项目指南

Windows 与 Android 在同一仓库维护。两端共用 core/tunnel 下的 Go 自适应分流引擎。平台接管、界面、密钥管理和本地存储留在各端。修改共享决策时同时验证 Windows 与 Android JNI 边界。

保护现有用户的网络和数据。默认使用隔离测试。涉及真实系统代理、TUN、VPN 或卸载的验收需明确操作范围。个人节点、流量、私钥、签名口令和本机测试产物不得进入 Git。

## 提交流程

在 Roxi 项目中，用户明确要求「提交」默认执行完整发布流程。若当次明确限定范围，按当次指令执行。讨论、查询提交状态或举例不触发发布。

1. 完成本次改动，递增产品版本和 Android `versionCode`，同步下载链接及相关文档。
2. 用 `open-code-review-delegate` 委派 OCR 审查全部本次改动，修复问题并运行相关回归测试。
3. 仅提交本次改动，推送分支，合并到 `main` 并推送，核对远端提交。
4. 按[发布核对](docs/common/RELEASE.md)从同一个合并提交构建签名包、验证升级与回退、打标签并发布 GitHub 正式版，复核公开附件及更新发现。
5. 按[覆盖升级验收](docs/project/UPGRADE_TESTS.md)为唯一确认的目标 Android 设备覆盖更新，核验签名、版本、UID、首次安装时间和连接状态。保留用户数据和网络偏好。无法确定目标或升级校验失败时，报告具体阻碍，不卸载、不清数据。

| 属性 | 文档 | 适用任务与边界 |
| --- | --- | --- |
| 公共 | [发布核对](docs/common/RELEASE.md) | 多平台发版的标签、签名、校验和发布顺序，不定义产品功能 |
| 项目 | [仓库首页](README.md) | 下载入口、双端功能清单和源码目录 |
| 项目 | [Windows 使用说明](docs/USAGE.md) | 使用、升级、迁移、网络恢复和数据。保留打包脚本要求的路径 |
| 项目 | [Android 使用说明](android/README.md) | 手机安装、VPN 授权、规则与本地数据。作为 Android 子工程首页 |
| 项目 | [双端验收](docs/project/FEATURES.md) | 已验证范围、待测项和两端的回归用例 |
| 项目 | [自适应分流依据](docs/project/ADAPTIVE_EVIDENCE.md) | 样本、试用、记忆、回退阈值和回归证据 |
| 项目 | [共享库与桌面开发](docs/project/DEVELOPMENT.md) | Rust 工作区、图标、测试样本、Windows 构建与打包验证 |
| 项目 | [Android 构建](android/BUILD.md) | Android 工具链、原生库、打包签名和依赖。包内来源说明引用此路径 |
| 项目 | [网络内核](core/README.md) | 补丁范围、上游许可和可复现构建。此文件按字节打入内核源码包 |
