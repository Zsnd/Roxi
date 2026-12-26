# 测试数据

- `test-ca.pem` 是测试证书的公开部分，只用于检查证书解析、导入和配置保存。无配套私钥。
- `loopback.json` 记录本地回环测试的模拟流量，目标为 `cdn.example.com`，进程为 `sample.exe`。Rust 通过回放验证分流判断。

请让测试数据独立于本地服务器和用户配置。真实节点验证使用进程环境变量，详见[构建与测试](../../docs/DEVELOPMENT.md)。
