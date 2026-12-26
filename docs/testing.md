# 测试中心

在工作台打开请求，点 **测试中心**。压力测试和黑盒用例使用当前编辑器内容、环境和临时变量。通过 MCP 调用时，可以传已保存的 `id` 或内联 `request`，二选一；`environment` 和 `variables` 可选。运行本地项目测试见[白盒测试配置](runner.md)。

以下示例使用 `apitty serve 8090` 提供的本地 `/echo`。请保持该服务运行；单独启动 `apitty mcp` 不会提供 HTTP 服务。

## 黑盒用例：同一接口覆盖多组输入

调用 `run_cases` 时传入以下参数。在工作台中，先填写对应的 GET 地址，再把 `cases` 数组粘贴到 **黑盒用例** 页。

```json
{
  "request": {"method": "GET", "url": "http://127.0.0.1:8090/echo"},
  "cases": [
    {"name": "正常值", "query": {"page": "1"}, "expect": {"status": 200, "json_equals": {"/query/page": "1"}}},
    {"name": "空值", "query": {"page": ""}, "expect": {"status": 200, "json_equals": {"/query/page": ""}}}
  ],
  "stop_on_failure": false
}
```

每组 1–50 条，整组预检通过后按顺序执行。各用例独立覆盖 `variables`，按键合并 `query` 和 `headers`（请求头名称忽略大小写），`body` 和 `expect` 各自整体替换。省略时沿用模板。把第二条预期改成 `"2"`，即使 HTTP 返回 200，业务断言也会失败。

`stop_on_failure: true` 遇到失败即停。查看 `success`、`failed`、`skipped` 和 `results`。例如某项 `run_id` 为 `12`，用 `get_run` 传 `{"id":12}` 查看请求和响应。多条不同请求的串行测试用 `run_batch`。

## 压力测试：观察吞吐与延迟

只对已授权、允许重复调用的接口运行。`start_load_test` 示例：

```json
{
  "request": {"method": "GET", "url": "http://127.0.0.1:8090/echo", "expect": {"status": 200}},
  "total": 20,
  "concurrency": 2,
  "rate": 5
}
```

1. 保存返回的 `job_id`，用 `get_load_test` 传 `{"job_id":"返回的任务编号"}` 轮询。`planned` 是计划数，`issued` 是已分派数，`total` 是已完成数。`rate` 是所有并发线程共享的每秒启动上限；`rps` 是实际平均每秒完成数。`p95_ms` 表示第 95 百分位耗时。
2. 需要提前结束时，点 **停止压测** 或用同一 `job_id` 调用 `stop_load_test`。停止只阻止继续分派，已发请求会等到结束或超时。继续轮询，直到 `phase` 为 `completed`、`stopped` 或 `failed`。若已全部分派，任务仍可能正常完成。
3. 以 `passed` 判断是否全部通过，结合 `statuses` 和 `failed` 排查问题。压测只保存汇总报告，不逐条写请求历史。若返回 `warning` 提示保存失败，请及时保留结果。

**实时任务只属于启动它的进程。** 一个进程同时只能运行一个压测，查询和停止需使用同一 MCP 进程或同一工作台服务。关闭测试弹窗不会停止任务；进程退出后无法续跑。启动新任务后，旧结果从已保存的报告读取。带附件的压测累计文件量最多 512 MiB。

## 行覆盖率

在 **覆盖率** 页选择或粘贴 LCOV、JaCoCo XML、Cobertura XML，也可用 `check_coverage` 传入报告正文。以下 LCOV 示例有两行可执行代码，命中一行，低于 80% 阈值，预期 `passed: false`。

```json
{
  "report": "SF:src/orders.rs\nDA:10,1\nDA:11,0\nend_of_record\n",
  "file_filter": "src/orders",
  "min_coverage": 80
}
```

`file_filter` 按路径包含的文本筛选；同一文件的同一行只统计一次。可传已有请求历史的 `run_id` 供追溯，关联本身不能证明该请求执行了这些代码。源报告最多 8 MiB、2000 个源文件，每个文件最多列出 100 个未覆盖行号。

## 工作区默认值与报告

`get_test_settings` 传 `{}` 读取默认值；`save_test_settings` 传 `{"rate":5}` 只更新指定字段。工作台点 **存为默认值** 保存当前页设置。单次调用的覆盖值不会修改默认值。

| 字段 | 初始值 | 范围 |
| --- | ---: | --- |
| `total` 请求总数 | 20 | 1–10000 |
| `concurrency` 并发数 | 2 | 1–32 |
| `rate` 每秒启动上限 | 10 | 1–200 |
| `min_coverage` 最低行覆盖率 | 80% | 0–100 |

使用相同工作区的进程共享默认值和已保存报告。**测试报告** 页可查看并导出 JSON。MCP 用 `list_reports` 传 `{}` 列出摘要，再用 `get_report` 传 `{"id":27}`，将 `27` 替换成实际 `report_id`。各类报告合计保留最近 100 份，每份最多 2 MiB；请求历史单独保留，报告中的 `run_id` 可能已过期。
