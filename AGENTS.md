# Roxi 项目指南

Windows 与 Android 在同一仓库维护。两端通过路径依赖使用同一份 Rust 分流库。平台接管、界面、密钥管理和本地存储留在各端。修改共享决策时同时验证 Windows 与 Android JNI 边界。

保护现有用户的网络和数据。默认使用隔离测试。涉及真实系统代理、TUN、VPN 或卸载的验收需明确操作范围。个人节点、流量、私钥、签名口令和本机测试产物不得进入 Git。

| 属性 | 文档 | 适用任务与边界 |
| --- | --- | --- |
| 公共 | [发布核对](docs/common/RELEASE.md) | 多平台发版的标签、签名、校验和发布顺序，不定义产品功能 |
| 项目 | [仓库首页](README.md) | GitHub 首页、安装包选择和目录定位 |
| 项目 | [Windows 使用说明](docs/USAGE.md) | 使用、升级、迁移、网络恢复和数据。保留打包脚本要求的路径 |
| 项目 | [Android 使用说明](android/README.md) | 手机安装、VPN 授权、规则与本地数据。作为 Android 子工程首页 |
| 项目 | [功能及验收](docs/project/FEATURES.md) | 双端对照、Windows F01–F30 和待测范围 |
| 项目 | [术语](docs/project/GLOSSARY.md) | 接管、协议、流量与延迟的界面含义 |
| 项目 | [自适应分流依据](docs/project/ADAPTIVE_EVIDENCE.md) | 样本、试用、记忆、回退阈值和回归证据 |
| 项目 | [共享库与桌面开发](docs/project/DEVELOPMENT.md) | Rust 工作区、Windows 构建测试及安装包验收 |
| 项目 | [Android 构建](android/BUILD.md) | Android 工具链、原生库、打包签名和依赖。包内来源说明引用此路径 |
| 项目 | [网络内核](core/README.md) | 补丁范围、上游许可和可复现构建。此文件按字节打入内核源码包 |
| 项目 | [图标](assets/README.md) | 图像来源与多尺寸资源生成 |
| 项目 | [测试样本](tests/fixtures/README.md) | 证书和回环样本的用途及边界 |
