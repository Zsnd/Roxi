# 自适应分流 · 下载表现与选路依据

本文记录[自适应分流功能](FEATURES.md)的选路依据。以下结论来自上游文档、源码和测试用例的静态核对。未运行第三方项目。示例和阈值用于验收设计，尚无 Roxi 实网标定结果。

## 0.5.1 回环验证

配套内核的 [TestRoxiDownload](../core/tunnel/roxi_download_test.go) 在本机创建临时 HY2 服务与直连 TCP 端口。使用 HTTPS 和 TUN 两类连接元数据，分别安排代理较快、直连较快的受控下载，每种场景各发 9 次 5 MiB 请求。核对试用前后出口、每条请求仅处理一次、换网撤销及旧选择失效。两组模拟不修改 Windows 系统代理、网卡或路由。

[回放数据](../tests/fixtures/loopback.json) 取自上述测试每组的三条代理和三条直连记录，已归一化时间起点、连接 ID 和代次。[Rust 回放测试](../src/adaptive/tests.rs) 故意让握手较快的一路下载较慢。两组判断均以稳定下载优势为准。这些数据仅用于回归测试，不能预测公网提速比例。

## 握手快，下载慢

假设同一网络、应用和下载域名上的两条线路都能稳定连接。

| 出口 | TLS 握手 | 持续下行 | 按稳定速度传输 100 MiB 的估算时间 |
| --- | ---: | ---: | ---: |
| 直连 | 35 ms | 0.8 MiB/s | 125 秒 |
| HY2 | 150 ms | 8 MiB/s | 12.5 秒 |

直连建立连接快 115 ms，但传这批数据大约多花 112.5 秒，估算未计握手和其他开销。若多次实测都如此，下载保留 HY2。反过来，直连握手略慢而持续下载稳定领先，也应有机会胜出。握手延迟只能作为连接阶段的判断依据。

## 哪些做法适合 Roxi

| 核对来源 | 上游做法 | Roxi 取舍 |
| --- | --- | --- |
| NetPilot 的[交付阶段](https://github.com/seanbao/netpilot/blob/162a80acdf6468ce17c681461cc6b27805c1a388/docs/smart-routing.md#L121-L137)与[评分实现](https://github.com/seanbao/netpilot/blob/162a80acdf6468ce17c681461cc6b27805c1a388/internal/routing/rank_transfer.go#L121-L161) | 把等量交付和持续吞吐分开比较，检查速度区间和中位数 | 优先采用。比较收齐 64 KiB、512 KiB 的用时以及持续下行，要求两路都有独立样本 |
| NetPilot 的[试用条件](https://github.com/seanbao/netpilot/blob/162a80acdf6468ce17c681461cc6b27805c1a388/internal/appservice/enhancement_target_transfer.go#L964-L999)与[真实 HTTPS 测试](https://github.com/seanbao/netpilot/blob/162a80acdf6468ce17c681461cc6b27805c1a388/mobile/mihomo/scoped_fair_https_transfer_linux_test.go#L303-L334) | 原路有基线才发放限量试用，测试核实实际出口 | 满足条件后自动试用后续自然发生的新连接，每轮最多 3 条，同时最多 1 条。上限用完无结论就停止 |
| silverq 的[域名缓存测试](https://github.com/hathawayANdRX105/silverq/blob/master/tests/route.rs#L79-L143)与[节点带宽估计](https://github.com/hathawayANdRX105/silverq/blob/master/src/scheduler/node.rs#L295-L328) | 切换有门槛，记录会过期，节点带宽会平滑处理 | 采用限频、过期和切换门槛。节点整体速度不能代表这个网站 |
| [xRouter 站点计数](https://github.com/freebee555/xrouter/blob/main/src/route/sitestat.rs#L264-L298)与 [AutoRoute 缓存键](https://github.com/hdwy001/autoroute-openclash/blob/main/internal/daemon/daemon.go#L282-L305) | 网络异常时停止学习，按网络和策略隔离记录 | 切网、唤醒或多个无关目标同时异常时先暂停学习。单一测速站失败不足以断定整网故障 |
| [Shadowpass 回退条件](https://github.com/justforlxz/shadowpass/blob/master/src/session.rs#L219-L243)与 [silverq 竞速](https://github.com/hathawayANdRX105/silverq/blob/master/src/dataplane/inbound/race.rs#L63-L80) | 两者对初始数据的重发边界不同 | 业务请求只走一路。独立握手可以并行，禁止双发业务数据、复制下载或中途重放 |
| [Mihomo Smart 分支](https://github.com/vernesong/mihomo/blob/15d3fbb6145a21f24d2b645a62c7214584b11e66/adapter/outboundgroup/smart.go#L910-L943) | 根据目标选出口，处理共享网络对应多个网站的问题 | 保留精确域名粒度。单个 HY2 节点暂不需要 ASN 归并、模型训练或更换内核 |
| [Chromium 网络质量估计](https://github.com/chromium/chromium/blob/main/net/nqe/throughput_analyzer.cc#L286-L332)与 [Media3 并发传输估计](https://github.com/androidx/media/blob/release/libraries/exoplayer/src/main/java/androidx/media3/exoplayer/upstream/experimental/CombinedParallelSampleBandwidthEstimator.java#L149-L181) | 排除微小、挂起和跨网观测，合并重叠的传输 | 同一次并发下载最多贡献一份样本。二者是测量机制参考 |
| [Envoy 异常恢复](https://github.com/envoyproxy/envoy/blob/main/docs/root/intro/arch_overview/upstream/outlier.rst#L96-L126) | 反复故障延长暂停期，健康检查成功可能掩盖实际故障 | 下载慢造成的降权需要新的可比下载证据才能提前解除。一次握手成功不能清零 |

## 实际观测

1. 「按规则」下默认自动观察原本会命中默认 HY2 的合格连接，包括之后符合条件的试用和自动直连。手动规则、远程规则和本地保护继续优先。首页「自适应」统一控制自动评估、试用和调整。
2. 在 [TCP 统计入口](../core/tunnel/statistic/tracker.go#L73-L94) 记录单调时钟和累计下行字节，覆盖普通读取、缓冲读取和解包读取。按实际出口记录，结束时只结算一次。复用已有字节计数，不重复累计。采样缺失、初始已带大量数据但缺少开始时间时丢弃相应阶段。
3. 计时起点取内核创建该连接跟踪器的时刻，分别记到达 4 KiB、64 KiB 和 512 KiB 的时间。后两者之差描述接下来 448 KiB 的交付。另从 512 KiB 后观察完整的 4 MiB 传输窗口，窗口内按实际新增字节除以真实经过时间。一个下载即使产生多个窗口，也只贡献一个速度中位数。阈值是 Roxi 初始方案。
4. 按网络、节点、规则代次、精确域名、应用、协议、端口、地址族区分样本。相同出口的并发活跃片段合计字节，按时间并集计时，不把并发数相加为样本数。并发规模显著不同、应用未知、网络变化、长时间空闲或计时不完整时放弃跨线路比较。异常停顿单独记录为待复查，既不填零，也不因未收完而视为成功。
5. HTTPS 下观察的是加密连接的传输量。[HTTP/2 可以在同一连接上并行传输多个请求](https://www.rfc-editor.org/rfc/rfc9113.html#section-5)。无法保证某一条连接对应一个文件，也无法提前知道下一条连接将传多少数据。同一应用和域名同时承载短交互和下载且无稳定偏好时，沿用原路。

## 选路和试用边界

- **先判断能否使用。** 仅处理未命中前序规则、能识别应用的目标。网站 HTTPS 检查两路 TLS，HTTP 和公网 IP 只使用真实流量。握手优势只能触发有限试用，不能建立长期选择。
- **让两边都有机会。** 从 0.5.3 起，HTTPS 双路握手通过且直连耗时至少低 20% 和 50 ms，或目标通过对应校验且已有代理样本或正在接收至少 4 KiB 的代理数据，可试用最多 3 条新连接，每次只试 1 条。进行中的传输不会充当已完成的比较样本。只在可确认的非计量网络运行，不复制用户请求。
- **按同一阶段比较。** 比较收齐 4 KiB、64 KiB、512 KiB 的耗时或持续吞吐。4 KiB 小样本不挤占更大阶段的证据。两边各有 3 份时，要求区间不重叠，耗时中位数降低至少 20% 和 50 ms，或速度中位数提高至少 25%。较少样本时，至少有 2 份独立直连、1 份代理，直连最差的表现仍需比代理最好的表现快一倍，耗时指标还要至少省 100 ms。
- **只改变新连接。** 只比较最近 30 分钟的同阶段数据。从 0.5.4 起，已确认的直连没有到期日，每次复用都要通过当前规则和地址检查。切网或换节点时隔离记忆，手动关闭自适应会清除记录。已有下载不迁移。若可比样本表明直连明显落后或真实直连连续失败，退出自动直连并进入冷却。

## 0.5.5 长期直连变慢时如何复核

默认参数见 [内核采样](../core/tunnel/statistic/roxi_delivery.go)、[复核状态](../core/tunnel/roxi_recheck.go)和 [Rust 选路](../src/adaptive.rs)。这些门槛用于没有近期代理基准时的复核，正常的双路样本比较仍独立生效。

1. 只接受已确认的自动直连。单条活跃下载先收满 512 KiB，再看连续两个各至少 6 秒的窗口，每个窗口至少收到 64 KiB 且速度都不超过 256 KiB/s。检测到同目标多条连接并行时，不用单条实时速度触发复核。还可由间隔不超过 10 分钟、互不重叠的两次同阶段慢传输触发。两种情况都取较快值作基准。超过 5 秒的读间隔会使该连接后续样本失效。
2. 只给同一应用、目标、端口和当前网络与节点的下一条合格连接一次走 HY2 的机会。机会保留 2 分钟，持续的慢速信号会刷新有效期。消耗后 10 分钟内不再安排，观察记录被替换仍保留本轮限频。重启或网络会话切换后重新计时。直连恢复正常可取消尚未完成的比较。
3. 对比 64 至 512 KiB 的相同区间，或比较预热后的持续吞吐。代理大文件可在两个完整 4 MiB 窗口后按较低速度提前反馈，已完成的连接可按相同阶段结算。短响应不作零速。代理速度至少是直连的 2 倍，且绝对优势至少 128 KiB/s，才因本次复核撤销直连并进入 30 分钟冷却。当前下载不中断。
4. 这只能判断实际交付表现。应用限速、服务端限速、连接复用都可能影响测速。若应用一直复用同一连接，程序没有新连接可供比较，也不会额外下载文件。

## 必测反例

| 输入 | 预期 |
| --- | --- |
| 两路都稳定，直连 35 ms、0.8 MiB/s，代理 150 ms、8 MiB/s，各 3 份下载样本 | 下载保留 HY2，随后 1 次直连握手成功不改变结论 |
| 下载表现对调，直连握手稍慢但传输稳定领先 | 满足门槛后，后续新连接自动直连 |
| 只有 HY2 下载记录，直连仅有 5 个快速握手 | 可触发限量试用，取得足够直连样本后再判断是否自动直连 |
| 同一次下载由 8 条重叠连接完成 | 最多计为 1 份独立样本，不能单独触发切换 |
| 播放器暂停、下载取消、握手竞速被取消、换网后旧连接仍在传输 | 不当作线路慢或失败，不跨网络累积 |
| 试用碰上短请求，没有足够大流量；试用期间远程规则刚好收录域名 | 不追加试用；新规则立即对后续连接优先，旧证据失效 |
| 同一域名中网页操作和文件传输的优胜路线相反，下一条连接用途不明 | 不按猜测选择出口，不干预已建立的连接 |
