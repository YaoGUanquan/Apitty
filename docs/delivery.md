# 从后端提测到 QA 复测

工作台和独立的 `apitty mcp` 读取同一工作区。先在 **设置 → 存储位置** 指定[报告、接口文档和用例目录](outputs.md)。如果两个入口看到的计划或路径不同，核对程序版本和 `APITTY_DATA_DIR`。升级前请退出旧进程并备份工作区；首次打开会在事务内升级至 SQLite 结构版本 3。

## 在工作台验收

1. 保存测试环境和请求，填好预期状态、业务字段和耗时。也可以从[后端契约](contracts.md)同步文档、确认候选用例并加入计划。
2. **提测 → 测试计划**：新建计划，填写环境、构建版本。添加接口、手工检查或[场景与权限](scenarios.md)，按模块、优先级、请求编号、标签或负责人搜索。可复用已存计划中的用例、复制、上移和编辑。依赖填排在前面的用例编号。点「保存版本」，变更会生成新版本；旧版不能覆盖别人的新编辑。
3. **发起提测**：选择计划版本、单个请求或契约，选择全量、冒烟、变更接口或失败复测。预览将列出目标、依赖、写操作、未覆盖项、阻塞原因及目录。请求编辑器的临时变量仅在同一环境且主动勾选时使用。权限回归须在本机登记固定策略并显式启用，写操作另行勾选。关联测试中心结果只读取已有报告，不会启动压测、采集或白盒命令。
4. **结果与复测**：按报告编号查看同一批次。点击计数筛选，展开失败项查看 HTTP、字段路径、预期、实际和修复建议。人工项由测试人员填写实际结果、证据、缺陷编号和判定。自动项只能补充记录，不能改判。可复制缺陷草稿，程序不会对外提交。补录后重新导出，旧文件保留。
5. 修复后点「仅复测失败项」，填写新构建版本，核对必要前置及写操作，再发起新执行。未复测、检查条件变化和证据缺失不会算作已修复。需验证上次阻塞或待人工的项目时，请另选完整范围。

## MCP 示例：不写测试脚本

先用 `apitty serve 8090` 启动本机示例服务。另一个进程使用同一工作区的 MCP；如果设置了 `APITTY_ALLOWED_ORIGINS`，需包含本机示例地址。以下示例仅用回环地址。每个 JSON 对象为一次工具调用的参数。

**1.** 先调用 `save_environment` 创建专用示例环境，再用 `qa_save_plan` 新建计划。环境同名会替换旧变量，请选未使用的名称。计划已有版本时，用 `qa_get_plan` 读取最新版本号并指定 `base_version`。

```json
{"name":"demo-qa","variables":{"base_url":"http://127.0.0.1:8090"}}
```

```json
{
  "plan":"orders-demo","base_version":0,"name":"订单回归","environment":"demo-qa","build":"v1",
  "cases":[
    {"id":"read","kind":"request","name":"读取样例","smoke":true,
     "request":{"method":"GET","url":"{{base_url}}/echo","query":{"order":"QA-1"},
       "expect":{"status":200,"json_equals":{"/query/order":"QA-1"}}}},
    {"id":"receipt","kind":"manual","name":"核对回执","expected":"回执显示 QA-1"}
  ]
}
```

也可将 `request` 整个替换为 `"request_id":12` 引用本机请求；每条用例可分别覆盖 `variables`、`query`、`body`、`expect`。用 `qa_export_plan` 预览，增加 `save:true` 导出脱敏计划和数据。另一工作区运行 `qa_import_plan` 时传入解析后的 `data`，检查缺失引用和同号请求的目标后另存。

**2.** 调用 `qa_preview`，检查 `selection`、`writes`、`blocked`、`uncovered`、`paths` 和 `can_run`。预览不发送请求，不写文档或交付文件。

```json
{"plan":"orders-demo","environment":"demo-qa","build":"v1","execution":"orders-demo-1"}
```

**3.** 调用 `qa_run`，原样传入预览参数，另加返回的 `confirm`。下方的占位值须替换。默认异步，轮询 `qa_report`；短任务可用 `wait:true`。只允许工作台人工验收。

```json
{"plan":"orders-demo","environment":"demo-qa","build":"v1","execution":"orders-demo-1","confirm":"替换为预览值","wait":true}
```

**4.** 用 `qa_report` 查看结果。上面的例子应是 1 条通过、1 条待人工。用 `next_offset` 读取下一页（默认 20 条，上限 50）。`qa_list` 可按计划、环境、版本、用例、路径、时间戳和状态筛选，翻页传 `before:next_before`。

中断后可用 `qa_report` 的 `status:"unexecuted"` 查找没有结果的计划项。对比基线时，`comparison.changes` 按用例编号匹配；权限矩阵的 `rules` 再按规则编号匹配。环境、样例或断言改变时会说明不可比较的原因。缺失的检查不会算作已修复。

```json
{"execution":"orders-demo-1","limit":10,"offset":0,"markdown":true}
```

## 常用参数

| 目的 | 提测预览和执行使用相同的参数 |
| --- | --- |
| 只测一个请求 | 用 `request_id` 替代 `plan`；版本化计划可传 `plan` 和 `version` |
| 同步文档并测试 | `contract:{source,version,update}`，update 使用已核对的 `contract_apply` 参数，version 与 base_version 一致。仅按契约执行时使用该来源的已保存用例；可先 `contract_plan` 检查。未确认项阻塞 |
| 选择用例 | `scope` 为 `all`、`smoke`、`changed`、`failed`。可另用 `include` 限定用例编号；变更范围需提供 `changed` 请求编号数组。自动补选必要前置 |
| 安全回归和写操作 | 已登记的权限用例需传 `security:true`；含写入的计划核对后仅在 `qa_run` 增加 `allow_writes:true`。模型不能登记策略或改目录 |
| 附加信息 | `related` 为已有测试中心报告编号数组，最多 10 份。普通请求可传本次 `variables`；不要把密钥写入计划、说明、样例或缺陷记录 |
| 修复复测 | 传 `scope:"failed"` 和 `baseline`（原 report_id），换用新 execution 与 build。默认沿用原计划和当次实际执行的契约版本，不再应用上次的文档更新。可明确指定新计划版本。按稳定编号匹配，环境、输入或规则变化保守列为不可比较 |

每批最多 100 个用例、250 次请求。每个工作区同时运行一个提测批次。相同执行编号及确认值只返回原结果；执行超过时限或连接断开后先按编号查询。`qa_cancel` 接受 `report_id` 或 `execution`，只停止后续调度，已发出的写操作不会回滚。进程退出后未完成任务标记为中断，不自动续发。请保持 MCP 进程运行至任务结束。

## 报告与证据

- `state` 是测试结论，`counts` 分列失败、阻塞、跳过、待人工、取消及未执行数。`evidence_complete` 表示证据是否齐全，`delivery_complete` 表示文件交付完整性。`passed` 需要测试通过且交付完整。HTTP 200 仍可能业务失败。安全检查只覆盖列出的授权样例。
- 默认生成 Markdown 与 JSON，有接口资料时额外生成文档。可分别用 `reports:false` 和 `documents:false` 关闭。实际路径在 `files`，失败在 `export_errors`。只重试保存用 `qa_export`，传 `report_id` 和 `formats` 数组（`md`、`json`、`docs`、`evidence`）。目录变化或导出证据包时先加 `preview:true`，再用相同编号、格式和返回的 `confirm` 提交，移除 preview。不会重发业务请求。
- 归档与最近 500 条调试历史相互独立。`history_available:false` 表示原历史已清理。只存摘要、关键断言及脱敏输入；附件不复制原文。单项明细超过 60 KiB 会精简并标明证据不完整。设置 → 证据留存可设置额外脱敏字段名、期限和容量。默认 90 天、256 MiB，超额会在发送前阻止新执行。预览后人工确认清理，固定保留的批次、已导出文件及防重放回执不受影响。

## 开发验证

在临时工作区使用回环服务运行 `cargo +stable test --locked --release`。主要案例见 [提测](../tests/delivery.rs)、[契约](../tests/contracts.rs)、[场景](../tests/scenarios.rs)、[保存位置](../tests/outputs.rs)。[迁移 SQL](../src/store/003_delivery.sql) 由 [Store::open](../src/store.rs) 执行。SQL 参数与条件见 [版本](../src/store/revisions.rs)、[提测回执](../src/app/delivery/runner.rs)、[证据与清理](../src/app/delivery/archive.rs)、[输出记录](../src/app/outputs/history.sql)。
