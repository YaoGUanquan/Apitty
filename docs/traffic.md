# 流量工作台

点击工作台顶部的 **流量**。要把一次 HTTP 调用变成可重复运行的接口测试，用本机调试代理或导入 HAR。要分析连接、耗时和包方向，可导入 PCAP、PCAPNG，或从 Wirefin 读取会话。

## 用本机示例走一遍

1. 运行 `apitty serve 8090`，打开 `http://127.0.0.1:8090/`。
2. 在 **流量 → 本机调试代理** 填写 `http://127.0.0.1:8090`。只填协议、主机和端口，不含 `/echo`。点击 **启动代理 → 复制代理地址**。
3. 把复制的地址作为测试应用的 HTTP 代理，发送 `GET http://127.0.0.1:8090/echo?hello=Apitty`。代理地址带有随机端口和临时 Basic 凭据，只给该应用使用，不需要修改系统代理。

   Windows 上也可以在另一个 PowerShell 窗口运行下面的示例。它从剪贴板读取地址，检查格式后通过标准输入传给 `curl.exe`。`noproxy` 的设置让本次请求也通过代理访问回环地址。

   ```powershell
   $apitProxy = (Get-Clipboard -Raw).Trim()
   if ($apitProxy -cnotmatch '^http://apitty:[a-f0-9]{32}@127\.0\.0\.1:[0-9]{1,5}$') {
       throw '请先点击 Apitty 的“复制代理地址”'
   }
   try {
       @(
           'proxy = "' + $apitProxy + '"'
           'noproxy = ""'
           'url = "http://127.0.0.1:8090/echo?hello=Apitty"'
       ) | curl.exe -q --config - --silent --show-error --fail
   } finally {
       Remove-Variable apitProxy
   }
   ```

4. 在列表中点击这条 `GET` 会话，确认状态为 `200`，响应 JSON 中 `query.hello` 为 `Apitty`。点击 **停止代理**。关闭面板不会停掉代理。
5. 点击 **转为请求**。工作台会打开草稿，不会自动发送。把 `hello` 改为 `again`，保留从会话提取的状态码断言，发送后检查 `query.hello`，再按 `Ctrl+S` 保存。可以在 **批量测试** 里选中该请求再次运行。

### 代理限制与排查

- 每个进程同时只允许一个授权目标，监听 `127.0.0.1`，最多 4 个并发连接，15 分钟后自动停止。地址丢失时，停止并重新启动即可生成新凭据。
- HTTP 支持 `GET`、`POST`、`PUT`、`PATCH`、`DELETE`、`HEAD`、`OPTIONS`。客户端应使用标准正向代理格式，请求行带完整 URL。上游超时 15 秒，不自动跟随重定向。
- `407`：检查代理凭据；`403`：检查协议、主机和端口是否与授权目标一致；`413`：请求体超过 256 KiB；`501`：请求带有 `Transfer-Encoding`、`Upgrade` 或 `Expect`；`502`：上游请求失败或响应体超过 1 MiB。
- HTTPS 使用 `CONNECT` 隧道，最多 120 秒，每个方向最多 8 MiB。隧道结束后才能看到连接元数据。代理不签发证书、不解密 TLS；要查看 HTTPS 请求内容，请从有权访问该内容的客户端导出 HAR 后导入。

若需限制访问目标，在启动对应进程前设置 `APITTY_ALLOWED_ORIGINS`。例如，下面只允许本机示例与 Wirefin 默认端口：

```powershell
$env:APITTY_ALLOWED_ORIGINS = 'http://127.0.0.1:8090,http://127.0.0.1:17890'
apitty serve 8090
```

该设置按协议、主机和端口精确匹配，作用于代理目标、Wirefin 服务地址、转为请求和发送请求。独立启动的 MCP 服务也需单独配置。未设置时默认可访问任意可达的 HTTP(S) 目标，调试代理仍限启动时指定的单一目标。

## 导入文件和筛选

进入 **流量 → 导入文件 → 选择文件**，选择 `.har`、`.pcap` 或 `.pcapng`。文件最多 1 MiB，单次最多 250 条会话，抓包文件最多 40,000 帧。

抓包文件按 TCP 或 UDP 的双向端点聚合。支持以太网、VLAN、裸 IP、回环和 Linux cooked 封装下的 IPv4、普通 IPv6 流量。对连续的 TCP 数据，工作台会尝试提取首个明文 HTTP 请求和响应。复用连接中的后续请求、乱序、截断、分片或加密数据可能无法还原。只有元数据的会话无法转为请求或导出 HAR。

按来源、方法、协议、地址、状态码或最小耗时筛选。上方汇总显示匹配会话的协议分布、HTTP 错误数（状态码 ≥ 400）、中位耗时、P95 和最长耗时。点击会话查看详细信息及可用的包时间线。要保留 HTTP 记录，勾选 1–50 条后点击 **导出 HAR**，单次最多 1 MiB。

## 读取 Wirefin 会话

1. 在 [Wirefin](https://github.com/yaheeai/wirefin) 中打开已授权的 `.pcap` 或 `.pcapng` 文件，也可使用已运行的授权采集。进入 **设置 → MCP 服务**（Windows/Linux 可按 `Ctrl+Shift+M`），启用本机 HTTP MCP，默认端口 `17890`。
2. 在 Apitty 的 **流量 → Wirefin** 填写端口，可选填查询词。如启用了认证，输入临时令牌。点击 **读取会话**，或勾选 **每 5 秒同步**。
3. 点击一条会话，再点击 **读取时间线**。手动读取后令牌会清除，如有需要请重新输入。切换接入面板或关闭流量窗口会停止定时同步并清除令牌。

Apitty 通过 `http://127.0.0.1:<端口>/mcp` 调用 `list_flows`，每次读取前 100 条，按 Wirefin 端口、流编号和服务端点合并。列表时间为同步时间。`get_flow_timeline` 最多读取 64 帧，只保留帧号、方向、相对时间和长度。Apitty 不会启动网卡采集或读取原始包内容。

## 从 MCP 操作

在同一个 `apitty mcp` 进程中按需调用下表工具。示例中的 `1` 要换成 `traffic_list` 返回的本地 `id`，不是 Wirefin 的流编号。启动代理后，测试客户端仍需按前面的步骤显式使用代理。

| 工具 | 参数示例 | 结果或下一步 |
| --- | --- | --- |
| `traffic_proxy_start` | `{"origin":"http://127.0.0.1:8090"}` | 返回 `proxy` 和含临时凭据的 `proxy_url`，不要把后者写入报告或日志。 |
| `traffic_proxy_stop` | `{}` | 停止当前代理。 |
| `traffic_list` | `{"query":"GET","source":"proxy","status":200,"min_ms":0,"limit":50}` | 返回 `flows`、`proxy`、`stats`。每页 1–100 条，下一页将 `next_before` 的值传给 `before`。 |
| `traffic_get` | `{"id":1}` | 查看会话详情。 |
| `traffic_to_request` | `{"id":1}` | 返回 `{"request":…}`。复核草稿后可将此对象传给 `save_request` 或 `send_request`。 |
| `traffic_import` | `{"format":"har","data":"<文件的标准 Base64 编码>"}` | `format` 还可填 `pcap`、`pcapng`。 |
| `traffic_export` | `{"ids":[1]}` | 返回 `har` 对象，由调用方保存为 JSON 文件。 |
| `traffic_wirefin` | `{"port":17890,"query":"HTTP"}` | 读取 Wirefin 会话，可选 `token`。 |
| `traffic_timeline` | `{"id":1}` | 读取对应 Wirefin 会话的时间线，可选 `token`。 |
| `traffic_clear` | `{}` | 清空当前进程的流量列表，不停止代理。 |

## 保存和脱敏

流量仅保存在当前进程的内存中，至多 250 条或约 4 MiB，超限后先淘汰旧记录。退出进程会丢失这些会话。桌面工作台与独立 MCP 服务的流量列表互相不可见；可以用 HAR 交换，也可以转为请求并保存到同一个 SQLite 工作区。**清空** 不影响已经保存的请求。

工作台只保留部分请求头和响应头。正文仅保留不超过 16 KiB 的完整 JSON 或请求端的 URL 编码表单。压缩、未知文本、二进制、超限或不完整的正文会省略。转为草稿时，不超过 100 个且名称非空、无重复的查询参数会拆到参数表；存在重复键时，整段查询串保留在 URL 中。

能识别的敏感值会替换为 `Bearer {{token}}`、`{{query_token}}`、`{{body_password}}` 等占位符，响应中的敏感字段会被遮盖。发送前请用临时变量补齐所需值，并检查省略的正文。保存或分享前请复核 URL 路径、自定义字段和响应内容，自动脱敏无法识别所有业务数据。
