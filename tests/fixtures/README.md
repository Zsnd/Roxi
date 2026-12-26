# 测试数据

- `test-ca.pem` 是测试证书的公开部分，只用于检查证书解析、导入和配置保存。无配套私钥。
- `loopback.json` 取自 [Go 回环下载测试](../../core/tunnel/roxi_download_test.go)，使用测试目标 `cdn.example.com` 和进程名 `sample.exe`。[共享库回放测试](../../crates/roxi-routing/src/tests.rs)用它验证握手与下载表现冲突时的出口选择。

测试样本应能离线复用，不依赖本机服务器或用户配置。真实节点验证使用进程环境变量指定本机配置，不将凭据或原始访问记录写入样本。
