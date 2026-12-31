# 自适应分流的判断与复核

握手速度可以触发直连试用。保留直连需要可比较的真实传输样本。以下阈值用于当前实现和回归测试，尚未在大规模公网环境标定。

## 实际观测

1. 「按规则」下默认观察经过本地保护、手动规则和远程规则筛选后仍未命中的合格 TCP 连接，包括之后符合条件的试用和自动直连。Windows 可统一关闭自动评估。Android 在「规则」页显示评估记录。
2. 在 [TCP 统计入口](../../core/tunnel/statistic/tracker.go#L73-L94) 记录单调时钟和累计下行字节，覆盖普通读取、缓冲读取和解包读取。按实际出口记录，结束时只结算一次。复用已有字节计数，不重复累计。采样缺失、初始已带大量数据但缺少开始时间时丢弃相应阶段。
3. 短响应计时从内核接收 TCP 连接开始，包含本次内核内的解析、规则判断和建连等待，不含应用在进入内核之前自行完成的 DNS 查询，分别记到达 4 KiB、64 KiB 和 512 KiB 的时间。后两者之差描述接下来 448 KiB 的交付。另从 512 KiB 后观察完整的 4 MiB 传输窗口，窗口内按实际新增字节除以真实经过时间。一个下载即使产生多个窗口，也只贡献一个速度中位数。
4. 按网络、节点、规则代次、精确域名、应用、协议、端口、地址族区分样本。相同出口的并发活跃片段合计字节，按时间并集计时，不把并发数相加为样本数。并发规模显著不同、应用未知、网络变化、长时间空闲或计时不完整时放弃跨线路比较。异常停顿单独记录为待复查，既不填零，也不因未收完而视为成功。
5. HTTPS 下观察的是加密连接的传输量。[HTTP/2 可以在同一连接上并行传输多个请求](https://www.rfc-editor.org/rfc/rfc9113.html#section-5)。无法保证某一条连接对应一个文件，也无法提前知道下一条连接将传多少数据。同一应用和域名同时承载短交互和下载且无稳定偏好时，沿用原路。

## 选路和试用边界

- **检查目标。** 仅处理未命中前序规则、能识别应用的目标。对只有域名的 TCP 80 或 443 连接，[内核](../../core/tunnel/roxi_domestic.go) 可在 300 ms 内解析并检查地址。所有结果均为公网 IP、排除节点地址且一致命中直连规则时，允许首条连接直连。其余目标中，HTTPS 检查两路 TLS，HTTP 和公网 IP 只使用真实流量。
- **限制试用次数。** HTTPS 双路握手通过且直连耗时至少低 20% 和 50 ms，或目标通过对应校验且已有代理样本或正在接收至少 4 KiB 的代理数据，每轮 10 分钟内最多试用 3 条新连接，每次只试 1 条。进行中的传输不会充当已完成的比较样本。Windows 仅在可确认的非计量网络评估。Android 按当前物理连接隔离，蜂窝网络也可能产生少量探测流量。两端都不会复制用户请求。
- **按同一阶段比较。** 比较收齐 4 KiB、64 KiB、512 KiB 的耗时或持续吞吐。4 KiB 小样本不挤占更大阶段的证据。两边各有 3 份时，要求区间不重叠，耗时中位数降低至少 20% 和 50 ms，或速度中位数提高至少 25%。较少样本时，至少有 2 份独立直连、1 份代理，直连最差的表现仍需比代理最好的表现快一倍，耗时指标还要至少省 100 ms。
- **只改变新连接。** 只比较最近 30 分钟的同阶段数据。已确认的直连没有到期日，每次复用都要通过当前规则和地址检查。切网或换节点时隔离记忆，Windows 手动关闭自适应会清除记录。已有下载不迁移。若可比样本表明直连明显落后或真实直连连续失败，退出自动直连并进入冷却。

## 双端复核与快速回退

两端共用[接入预算](../../core/tunnel/roxi_budget.go)、[采样](../../core/tunnel/statistic/roxi_delivery.go)、[健康评估](../../core/tunnel/roxi_health.go)、[复核限频](../../core/tunnel/roxi_recheck.go)、[传输比较](../../core/tunnel/roxi_assess.go)和 [Go 分流决策](../../core/tunnel/roxi_learning.go)。下面是当前测试参数，实际耗时还会受到网络和设备调度影响。

1. 自动直连的地址校验与拨号共用一个预算。试用时为 900 ms，已确认但无近期耗时记录时为 1,200 ms，最近失败后为 500 ms。其余按近期平滑耗时的四倍加 200 ms 计算，限制在 450 至 1,800 ms。单条连接等待超过预算的三分之一（最长 450 ms）后，可预热 HY2 会话。预热不发送目标地址和用户数据，全局最多两个。预热成功不代表目标可达。应用首包一旦尝试发送，就不重放。
2. 短网页按首批数据到达时间比较，下载按有效吞吐比较。优先使用两路都有的下载阶段。只有单侧有下载数据时，仍可使用同阶段的网页对照。读间隔超过 5 秒会放弃不完整窗口，恢复传输后可继续采样。已暂停的连接不会重新贡献首批响应时间。
3. 直连下载超过 512 KiB 后，两个连续、至少 6 秒的有效低速窗口，或 10 分钟内两次独立的同阶段低速传输，仍能触发 256 KiB/s 低速复核。另按阶段保留最近最多 7 个正常值，至少积累 3 个。连续 3 次下载速度低于历史中位数的 40%，或连续 3 次网页耗时超过中位数的 2 倍且多出至少 100 ms，也安排复核。并发争用不能作为单条线路变差的证据。
4. 只利用同一目标、同一应用后续自然产生的连接比较 HY2，不主动下载测速文件。取到有效样本后冷却 10 分钟。无效结果可在 15 秒后重试，同一目标 10 分钟内最多 3 次。代理吞吐至少是直连的两倍且多出 128 KiB/s，或网页耗时不超过直连的一半且至少减少 100 ms，才按本轮复核撤销直连。既有下载不迁移，持续复用单个连接时仍要等下一条连接。
5. 独立于 128 个观察位置的短期记录最多 512 条。证据不足或地址变化先等 30 秒，DNS 连续失败先等 1 分钟，连续拨号失败先等 5 分钟，代理实测明显更快时优先用代理 1 小时。同一原因反复出现时延长，最长 4 小时。短期记录跟随网络会话，长期直连单独加密保存。Android 网络连接代次变化后重新验证，防止在相同网段的另一处网络自动恢复旧授权。

## 回环验证与反例

[TestRoxiDownload](../../core/tunnel/roxi_download_test.go) 在本地创建临时 HY2 服务和直连 TCP 端口，分别模拟代理更快和直连更快的下载。用 HTTPS 和 TUN 连接元数据验证出口、单次请求只处理一次、换网撤销和旧选择失效，不修改系统网卡或路由。

[回放样本](../../tests/fixtures/loopback.json) 从每组取三条代理和三条直连记录，已归一化时间起点、连接 ID 和代次。[原算法基准](../../crates/roxi-routing/src/tests.rs) 和 [Go 状态转换测试](../../core/tunnel/roxi_learning_test.go) 回放同一份样本，验证握手较快但下载较慢时稳定下载优势优先。[Go 比较测试](../../core/tunnel/roxi_assess_test.go) 另行验证阈值、样本去重和传输窗口。样本不能预测公网提速比例。

| 输入 | 预期 |
| --- | --- |
| 两路都稳定，直连 35 ms、0.8 MiB/s，代理 150 ms、8 MiB/s，各 3 份下载样本 | 下载保留 HY2，随后 1 次直连握手成功不改变结论 |
| 下载表现对调，直连握手稍慢但传输稳定领先 | 满足门槛后，后续新连接自动直连 |
| 只有 HY2 下载记录，直连仅有 5 个快速握手 | 可触发限量试用，取得足够直连样本后再判断是否自动直连 |
| 同一次下载由 8 条重叠连接完成 | 最多计为 1 份独立样本，不能单独触发切换 |
| 播放器暂停、下载取消、握手竞速被取消、换网后旧连接仍在传输 | 不当作线路慢或失败，不跨网络累积 |
| 试用碰上短请求，没有足够大流量，随后远程规则收录域名 | 不追加试用。新规则立即对后续连接优先，旧证据失效 |
| 同一域名中网页操作和文件传输的优胜路线相反，下一条连接用途不明 | 不按猜测选择出口，不干预已建立的连接 |

## 设计依据

以下资料用于核对设计，未运行第三方项目。

- 分阶段比较和限量试用参考 NetPilot 的[交付阶段](https://github.com/seanbao/netpilot/blob/162a80acdf6468ce17c681461cc6b27805c1a388/docs/smart-routing.md#L121-L137)、[评分实现](https://github.com/seanbao/netpilot/blob/162a80acdf6468ce17c681461cc6b27805c1a388/internal/routing/rank_transfer.go#L121-L161)、[试用条件](https://github.com/seanbao/netpilot/blob/162a80acdf6468ce17c681461cc6b27805c1a388/internal/appservice/enhancement_target_transfer.go#L964-L999)和[真实 HTTPS 测试](https://github.com/seanbao/netpilot/blob/162a80acdf6468ce17c681461cc6b27805c1a388/mobile/mihomo/scoped_fair_https_transfer_linux_test.go#L303-L334)。
- 并发和暂停时的样本筛选参考[Chromium 网络质量估计](https://github.com/chromium/chromium/blob/main/net/nqe/throughput_analyzer.cc#L286-L332)与[Media3 并发传输估计](https://github.com/androidx/media/blob/release/libraries/exoplayer/src/main/java/androidx/media3/exoplayer/upstream/experimental/CombinedParallelSampleBandwidthEstimator.java#L149-L181)。
- 目标与网络隔离参考[xRouter 站点计数](https://github.com/freebee555/xrouter/blob/main/src/route/sitestat.rs#L264-L298)、[AutoRoute 缓存键](https://github.com/hdwy001/autoroute-openclash/blob/main/internal/daemon/daemon.go#L282-L305)和[Mihomo Smart 分支](https://github.com/vernesong/mihomo/blob/15d3fbb6145a21f24d2b645a62c7214584b11e66/adapter/outboundgroup/smart.go#L910-L943)。切换门槛参考 silverq 的[域名缓存测试](https://github.com/hathawayANdRX105/silverq/blob/master/tests/route.rs#L79-L143)与[节点带宽估计](https://github.com/hathawayANdRX105/silverq/blob/master/src/scheduler/node.rs#L295-L328)。
- 首包重发边界和冷却策略参考[Shadowpass 回退条件](https://github.com/justforlxz/shadowpass/blob/master/src/session.rs#L219-L243)、[silverq 竞速](https://github.com/hathawayANdRX105/silverq/blob/master/src/dataplane/inbound/race.rs#L63-L80)和[Envoy 异常恢复](https://github.com/envoyproxy/envoy/blob/main/docs/root/intro/arch_overview/upstream/outlier.rst#L96-L126)。Roxi 不会重放业务数据。
