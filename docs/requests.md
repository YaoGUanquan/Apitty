# 调试请求与批量回归

[返回首页](../README.md) · [接入 Codex](../README.md#接入-codex) · [工作区与数据安全](workspace.md)

## 在工作台发送和保存

1. 在左侧选择 **本地示例 → 提交 JSON**。示例使用工作台自身的 `/echo`，请求只发往本机。
2. 点 **发送**（`Ctrl+Enter`）。在响应区检查状态码 `200` 和 `/body/hello` 的值 `Apitty`。
3. 将请求体中的 `hello` 值改成 `"Hello"`，保留原断言再发送。尽管 HTTP 状态仍为 `200`，字段断言会失败。打开响应区的 **断言** 查看差异。
4. 还原请求体，按 `Ctrl+S` 保存。保存多个请求后，点 **批量测试** 勾选运行。批量测试读取已保存版本，修改后请先保存。

如果已删除内置示例，可以用下方的[请求模板](#通过-mcp-保存和发送)重试。多次启动工作台时，建议[固定端口](workspace.md#启动方式)，避免保存的 `/echo` 地址失效。

## 整理请求集

在请求集空白处右键新建接口或文件夹。右键文件夹或接口（也可点右侧 **…**），可以在当前文件夹新建接口，或将已有接口移动到其他文件夹。文件夹对应原来的单层分组，可先创建再放入接口。

拖动接口到另一行的上半部或下半部可调整顺序，拖到文件夹标题上可移到末尾。拖动文件夹标题可以调整文件夹顺序。搜索或批量删除时暂停拖拽。顺序保存在工作区，工作台批量测试按列表顺序执行；MCP 分页和按分组执行的原有顺序不变。

## 批量删除

右键接口、本地示例或文件夹可单独删除；删除文件夹会同时删除其中的请求。历史记录点右侧垃圾桶删除。点 **批量删除**，勾选请求、分组、本地示例或历史记录，再点 **删除所选** 并确认。搜索时只选择匹配项；历史的全选只覆盖已加载的记录，**清空历史记录** 才会包含未加载的记录。

删除请求会保留历史和未保存的编辑，引用这些请求的测试需要重新配置。内置示例与同名的已保存请求相互独立，删除内置示例后，重启同一工作区仍然生效。

## 环境与接口路径

打开工作台时，如果还没有环境，会创建并选中 **本地环境**（`http://127.0.0.1:8080`）。已有地址会保留。管理环境时可新建、改名、修改地址和变量，或用 ↑ ↓ 调整顺序。列表至少保留一个环境。要恢复本地地址，点击地址栏前缀 → **管理环境 → 填入本地 8080 → 保存并使用环境**。

点击前缀可快速切换环境或转为完整 URL。地址栏下方预览路径拼接结果，变量占位符保留到发送时。**临时变量** 在环境面板底部，切换环境会清除临时值。

在环境中配置前置 URL，例如 `https://qa.example.org:8443/api`。新接口只填 `/orders/{{id}}`，保存为 `{{base_url}}/orders/{{id}}`。切换环境即可改变目标。粘贴完整地址或使用其他变量仍按原模板发送。可将单个已保存请求或整个分组[导出为 Postman Collection 2.1 JSON](imports.md)，供 Postman 和 Apifox 导入。

## 请求头

**请求头 → 自动请求头** 显示默认的 `Accept: */*`、`User-Agent: Apitty/版本号`、`Cache-Control: no-cache` 和 `Accept-Encoding: gzip`。有 Range 时默认改用 `Accept-Encoding: identity`。按正文类型和文件 MIME 生成 Content-Type；Host、长度和上传边界由客户端处理。点击“自定义”可覆盖，名称不区分大小写。要关闭压缩协商，将 Accept-Encoding 设为 `identity`。

可取消勾选 User-Agent、Cache-Control 和普通请求体的 Content-Type。MCP 在请求对象中传 `"disabled_default_headers":["user-agent","cache-control"]`，也可指定 `"content-type"`。multipart 的 Content-Type 和边界必须自动生成。保存模板只保留手填项和关闭选项；历史的 `sent.headers` 包含生效的默认值，不记录传输层动态生成的边界。

## 通过 MCP 保存和发送

先用 `apitty serve 8090` 启动[本地服务](workspace.md#启动方式)，再让 MCP 客户端依次调用下面的工具。每个代码块是一次调用的 `arguments`。

**1. `save_environment`：** 创建示例环境。同名环境的变量会被整体替换；如果已有同名环境，请换一个名称，并同步修改后续的 `environment`。

```json
{"name":"demo-local","variables":{"base_url":"http://127.0.0.1:8090"}}
```

**2. `save_request`：** 保存请求模板，记下返回的 `id`。示例同时检查状态码、耗时、响应文本和两个业务字段。

```json
{
  "request": {
    "collection": "本地回归",
    "name": "创建用例",
    "description": "验证本地服务收到的项目名和语言参数。",
    "parameter_docs": {"query.lang": "语言代码", "body.project": "项目名"},
    "response_example": "{\"body\":{\"project\":\"Apitty\"}}",
    "method": "POST",
    "url": "{{base_url}}/echo",
    "query": {"lang": "zh"},
    "headers": {"Accept": "application/json"},
    "body_type": "json",
    "body": "{\"project\":\"Apitty\"}",
    "timeout_ms": 15000,
    "expect": {
      "status": 200,
      "max_ms": 2000,
      "contains": "Apitty",
      "json_equals": {"/body/project": "Apitty", "/query/lang": "zh"}
    }
  }
}
```

**3. `send_request`：** 把下面的 `7` 换成刚才的请求编号。也可以用上一步完整的 `request` 对象替换 `id`，保留 `environment`。

```json
{"id":7,"environment":"demo-local"}
```

检查 `response.passed` 是否为 `true`。如果未通过，查看 `response.checks` 和 `response.error`。返回的顶层 `id` 是这次执行的历史编号，供 `get_run` 查询。

**4. `run_batch`：** 按已保存的请求编号顺序运行。可在 `ids` 中追加其他本地示例编号。

```json
{"ids":[7],"environment":"demo-local","stop_on_failure":true}
```

确认 `failed` 和 `skipped` 都是 `0`，再用 `results` 中的历史编号查看各条结果。

## 请求与历史工具速查

| MCP 工具 | 主要参数与返回 |
| --- | --- |
| `send_request` | 传 `request` 或已保存的 `id`。可选 `environment` 和 `variables`。检查 `response.passed`、`checks` 和 `error` |
| `run_batch` | 三选一：有序 `ids`、内联 `requests`、按创建顺序执行的 `collection`。可设置 `stop_on_failure`，返回 `planned`、`total`、`passed`、`failed`、`skipped` 和每项摘要 `results` |
| `save_request`、`get_request`、`delete_request` | 保存时不传 `id` 为新建，传入则替换指定请求。读取和删除使用 `id` |
| `list_requests` | 返回不含正文的摘要，下一页使用 `before: next_before` |
| `list_samples` | 返回当前工作区仍可用的内置示例方法，如 `{"samples":["GET","POST"]}` |
| `delete_items` | 单删或批量删除，例如 `{"run_ids":[12]}`、`{"request_ids":[3,5],"collection":"订单"}`、`{"samples":["GET","POST"]}`。可组合三种数组；`collection` 只校验分组，不会扩大范围。整组删除需先从 `list_requests` 各页取齐该组 ID。重复或失效的条目会取消整批操作。返回 `deleted` 数量。 |
| `save_environment`、`delete_environment` | 用 `name` 标识环境。保存时 `variables` 整体替换原值 |
| `list_environments` | 下一页使用 `after: next_after` |
| `list_history`、`get_run`、`clear_history` | 历史按新到旧排列，下一页用最后一个 `id` 作为 `before`。按运行 `id` 查看模板 `request`、脱敏后的参数 `sent` 和响应 `response`。清空操作删除全部历史 |

支持 GET、POST、PUT、PATCH、DELETE、HEAD、OPTIONS；请求体可选 `none`、`json`、`text`、`form`、`xml`、`binary` 或 `multipart`。参数和请求头是字符串映射。`{{变量名}}` 可用于地址、参数值、请求头值、文本正文及 multipart 普通字段；JSON 变量放在双引号内。断言采用 JSON Pointer 路径，例如 `/items/0/id`。未指定状态码时要求 2xx，所有断言都满足才通过。工具调用成功并不等于测试通过。

## 相关指南

| 任务 | 工作台入口 | MCP 工具 |
| --- | --- | --- |
| [发送 JSON、XML、ZIP 或 multipart](attachments.md) | 请求体 → 选择类型、文件和 MIME | `upload_attachment`、`delete_attachment`、`send_request` |
| [Apifox、Postman 双向交换和前置 URL](imports.md) | 导入数据 → 预览；导出数据 → Apifox / Postman / Markdown | `preview_import`、`import_collection`、`export_collection`、`export_markdown` |
| [提测、人工验收、报告和失败复测](delivery.md) | 提测 → 测试计划 / 发起提测 / 结果与复测 | `qa_save_plan`、`qa_preview`、`qa_run`、`qa_report`、`qa_export` |
| [接口文档与契约用例](contracts.md) | 提测 → 契约文档 | `contract_preview`、`contract_apply`、`contract_generate`、`contract_export` |
| [多步场景与授权安全回归](scenarios.md) | 提测 → 场景与权限 | `scenario_catalog`、`scenario_preview`、`qa_run` |
| [报告、文档、用例和其他文件的保存位置](outputs.md) | 提测 → 设置 · 存储位置 | `output_export`；目录由用户在工作台设置 |
| [压测、黑盒用例、行覆盖率和报告](testing.md) | 测试中心 | `start_load_test`、`get_load_test`、`stop_load_test`、`run_cases`、`check_coverage`、`list_reports`、`get_report` |
| [运行本机项目测试](runner.md) | 测试中心 → 白盒测试 | `list_test_profiles`、`run_whitebox` |
| [代理、HAR、PCAP/PCAPNG 和 Wirefin](traffic.md) | 流量 → 选择来源 → 筛选 → 转为请求 | `traffic_list`、`traffic_get`、`traffic_to_request` 等 10 个工具 |
| [配置模型和调整测试默认值](assistant.md) | AI 助手 → 模型设置；测试中心 → 存为默认值 | `get_test_settings`、`save_test_settings`；模型密钥仅在工作台设置 |
