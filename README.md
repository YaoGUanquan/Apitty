# Apitty

用一个 Rust 可执行文件调试 HTTP 接口、批量回归、压测和分析流量。可以用桌面工作台、内置 AI 助手，也可以让 Codex 等 MCP 客户端直接运行测试。三个入口共用本地 SQLite 工作区；独立的 MCP 进程无需打开桌面窗口。

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/dark.png">
  <img src="docs/workbench.png" alt="Apitty 工作台：向本地示例发送 JSON 请求，检查参数、响应与断言">
</picture>

## 按任务查找

| 任务 | 工作台入口 | MCP 工具 |
| --- | --- | --- |
| [发送 JSON、XML、ZIP 或 multipart](docs/attachments.md) | 请求体 → 选择类型、文件和 MIME | `upload_attachment`、`delete_attachment`、`send_request` |
| [Apifox、Postman 双向交换和前置 URL](docs/imports.md) | 导入接口 → 预览；文档 → 导出到 Apifox / Postman | `preview_import`、`import_collection`、`export_collection`、`export_markdown` |
| [提测、人工验收、报告和失败复测](docs/delivery.md) | 提测 → 测试计划 / 发起提测 / 结果与复测 | `qa_save_plan`、`qa_preview`、`qa_run`、`qa_report`、`qa_export` |
| [接口文档与契约用例](docs/contracts.md) | 提测 → 契约文档 | `contract_preview`、`contract_apply`、`contract_generate`、`contract_export` |
| [多步场景与授权安全回归](docs/scenarios.md) | 提测 → 场景与权限 | `scenario_catalog`、`scenario_preview`、`qa_run` |
| [报告、文档、用例和其他文件的保存位置](docs/outputs.md) | 设置 → 存储位置 | `output_export`；目录由用户在工作台设置 |
| [压测、黑盒用例、行覆盖率和报告](docs/testing.md) | 测试中心 | `start_load_test`、`get_load_test`、`stop_load_test`、`run_cases`、`check_coverage`、`list_reports`、`get_report` |
| [运行本机项目测试](docs/runner.md) | 测试中心 → 白盒测试 | `list_test_profiles`、`run_whitebox` |
| [代理、HAR、PCAP/PCAPNG 和 Wirefin](docs/traffic.md) | 流量 → 选择来源 → 筛选 → 转为请求 | `traffic_list`、`traffic_get`、`traffic_to_request` 等 10 个工具 |
| [配置模型和调整测试默认值](docs/assistant.md) | AI 助手 → 模型设置；测试中心 → 存为默认值 | `get_test_settings`、`save_test_settings`；模型密钥仅在工作台设置 |

## 开始使用

已有 Windows 版本时，双击 `apitty.exe`。在左侧选择 **本地示例 → 提交 JSON**，点 **发送**，在响应区查看正文和断言。示例由工作台自身的 `/echo` 提供，不访问外部服务。`Ctrl+Enter` 发送，`Ctrl+S` 保存。保存多个请求后，点击 **批量测试** 即可勾选运行。

从源码构建需要稳定版 Rust 和 C/C++ 工具链。在 Windows 上使用 MSVC、Windows SDK 和系统 WebView2 运行时。界面随程序编译，无需安装前端依赖。

```powershell
cargo build --release --locked
.\target\release\apitty.exe
```

| 启动命令 | 用途 |
| --- | --- |
| `apitty` | Windows 桌面窗口；其他系统启动本地服务并打印地址 |
| `apitty serve 8090` | 浏览器访问 `http://127.0.0.1:8090/`，按 Ctrl+C 停止服务 |
| `apitty mcp` | 标准输入输出（stdio）MCP 服务，供客户端自动启动，无窗口、不监听端口 |

工作台仅监听 `127.0.0.1`，省略端口时随机分配。要重复运行保存的 `/echo` 请求，建议使用固定端口。不同进程共享工作区时，点击侧栏刷新按钮查看其他进程保存的数据。

**并行试用**：将程序放在可写的独立文件夹，在程序旁创建空文件 `apitty.portable`。该程序启动的桌面、浏览器服务和 MCP 会共用旁边的 `data` 文件夹，与旧版数据隔离。显式指定的 `APITTY_DATA_DIR` 优先于便携模式。

**升级旧工作区**：先退出使用同一工作区的旧工作台和 MCP，备份工作区目录。0.2 首次打开时会在事务内升级数据库，保留原有请求、环境和历史，增加设置、报告、契约与计划版本、提测证据表（数据库版本 3）。旧程序无法重新打开升级后的库。需要回退时先退出 0.2，保留新工作区副本，再用旧版打开升级前的备份。

## 检查和安装更新

Windows 桌面端启动约 3 秒后会静默检查 [GitHub Releases](https://github.com/YaoGUanquan/Apitty/releases)，之后每 4 小时再检查一次。仅正式发布的更高版本会触发提醒。点击右下角版本号也能手动检查，查看更新说明和大小。选择“稍后”后，本次运行期间同一版本只保留底部徽标。

在 Windows x64 桌面端点击 **立即更新**，等待下载、SHA-256、架构和文件版本校验通过，再关闭并重新打开 Apitty。可以收起进度窗口继续工作。更新只替换当前程序，保留便携标记和工作区；已运行的 MCP 在客户端重新连接后使用新版本。浏览器模式只能手动检查，模型无法发起安装。检查更新会直接访问 GitHub，不发送工作区数据。

若仓库还没有正式版本，界面会显示“暂未发布正式版本”。网络错误可以手动重试。安装目录不可写时，可在 Releases 核对校验值，退出相关进程后手动替换原路径的程序。若替换过程中意外断电导致原程序文件缺失，可核对同目录 `*.apitty-*.previous` 备份并恢复原文件名。维护者请看[发布手册](docs/release.md)。

## 接入 Codex

将程序放在固定位置。打开 **MCP** 面板，复制当前路径对应的注册命令到 PowerShell 执行一次。也可以在项目根目录运行：

```powershell
codex mcp add apitty -- (Resolve-Path .\target\release\apitty.exe).Path mcp
codex mcp get apitty
```

在加载新配置的会话里，可以直接说：

> 用 Apitty 向 `http://127.0.0.1:8090/echo` 发送 POST 请求，JSON 为 `{"project":"Apitty"}`。检查状态码 200、返回的 `/body/project` 为 `Apitty`。保存到“本地回归”分组，再运行该分组，列出每条结果和历史编号。

上面的例子需要先启动 `apitty serve 8090`。测试自己的接口时换成目标地址即可。其他支持 stdio 的客户端可以复制工作台中的 JSON 配置。删除 Codex 注册使用 `codex mcp remove apitty`。

工具列表可通过 MCP 的 `tools/list` 查看。也可以直接说：

> 用 Apitty 预览 qa 环境的订单回归计划，构建版本为 v2。确认后执行，告诉我业务失败、待人工项和报告路径。

> 用 Apitty 预览这份 Postman 集合，列出无法转换的项目和需要补的变量。确认后导入“订单回归”，为每个接口写说明，导出 Markdown。

> 对已保存的本地回显接口做 20 次压测，并发 2，每秒最多启动 5 次。用同一进程轮询到结束，给出通过数、失败数、P95、状态码分布和报告编号。

## 环境与接口路径

在环境中配置前置 URL，例如 `https://qa.example.org:8443/api`。新接口只填 `/orders/{{id}}`，保存为 `{{base_url}}/orders/{{id}}`。切换环境即可改变目标。粘贴完整地址或使用其他变量仍按原模板发送。可将单个已保存请求或整个分组[导出为 Postman Collection 2.1 JSON](docs/imports.md)，供 Postman 和 Apifox 导入。

## 请求头

**请求头 → 自动请求头** 显示默认的 `Accept: */*`、`User-Agent: Apitty/版本号`、`Cache-Control: no-cache` 和 `Accept-Encoding: gzip`。有 Range 时默认改用 `Accept-Encoding: identity`。按正文类型和文件 MIME 生成 Content-Type；Host、长度和上传边界由客户端处理。点击“自定义”可覆盖，名称不区分大小写。要关闭压缩协商，将 Accept-Encoding 设为 `identity`。

可取消勾选 User-Agent、Cache-Control 和普通请求体的 Content-Type。MCP 在请求对象中传 `"disabled_default_headers":["user-agent","cache-control"]`，也可指定 `"content-type"`。multipart 的 Content-Type 和边界必须自动生成。保存模板只保留手填项和关闭选项；历史的 `sent.headers` 包含生效的默认值，不记录传输层动态生成的边界。

## 请求与测试

下面是 `save_request` 的参数，也是 `send_request` 可直接使用的模板结构。先用 `save_environment` 保存 `{"name":"本地","variables":{"base_url":"http://127.0.0.1:8090"}}`，然后在执行时指定 `"environment":"本地"`。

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

| MCP 工具 | 主要参数与返回 |
| --- | --- |
| `send_request` | 传 `request` 或已保存的 `id`。可选 `environment` 和 `variables`。检查 `response.passed`、`checks` 和 `error` |
| `run_batch` | 三选一：有序 `ids`、内联 `requests`、按创建顺序执行的 `collection`。可设置 `stop_on_failure`，返回 `planned`、`total`、`passed`、`failed`、`skipped` 和每项摘要 `results` |
| `save_request`、`get_request`、`delete_request` | 保存时不传 `id` 为新建，传入则替换指定请求。读取和删除使用 `id` |
| `list_requests` | 返回不含正文的摘要，下一页使用 `before: next_before` |
| `save_environment`、`delete_environment` | 用 `name` 标识环境。保存时 `variables` 整体替换原值 |
| `list_environments` | 下一页使用 `after: next_after` |
| `list_history`、`get_run`、`clear_history` | 历史按新到旧排列，下一页用最后一个 `id` 作为 `before`。按运行 `id` 查看模板 `request`、脱敏后的参数 `sent` 和响应 `response`。清空操作删除全部历史 |

支持 GET、POST、PUT、PATCH、DELETE、HEAD、OPTIONS；请求体可选 `none`、`json`、`text`、`form`、`xml`、`binary` 或 `multipart`。参数和请求头是字符串映射。`{{变量名}}` 可用于地址、参数值、请求头值、文本正文及 multipart 普通字段；JSON 变量放在双引号内。断言采用 JSON Pointer 路径，例如 `/items/0/id`。未指定状态码时要求 2xx，所有断言都满足才通过。工具调用成功并不等于测试通过。

## 数据边界

- `APITTY_DATA_DIR` 可指定工作区。默认数据库在系统本地应用数据目录的 `Apitty/apitty.sqlite3`，Windows 为 `%LOCALAPPDATA%\Apitty\apitty.sqlite3`。模板、环境、历史和报告为本地明文数据。普通请求历史保留最近 500 次，测试中心报告保留最近 100 份。提测归档独立留存，默认 90 天、256 MiB，手动确认清理。导出文件默认放在工作区 `exports`，可按类别修改。附件在工作区 `attachments` 子目录，清空历史不会删除文件。
- 实时压测进度、流量会话和代理只属于启动它们的进程。压测只存汇总，停止时等待在途请求结束。流量保存在内存中，可转为请求保存或导出 HAR。HTTPS 隧道只记录连接元数据。
- 认证头写作 `Bearer {{token}}`，在临时变量或调用的 `variables` 中提供值。临时值覆盖环境同名变量。`token`、`api_key`、`password` 等常见敏感名称会触发脱敏；普通变量展开后会进入历史。任意文本、非标准字段和重新编码的秘密不能保证识别，避免提交含密钥的请求名、正文、断言和日志。
- 只接入受信任的 MCP 客户端。默认可访问本机网络能到达的 HTTP(S) 地址。要限制目标，在对应进程设置 `APITTY_ALLOWED_ORIGINS`，如 `https://api.example.org,http://127.0.0.1:8090`。按协议、主机、端口匹配，不跟随重定向，不使用系统代理，不关闭证书验证。
- 每批 1–50 条，整批预检后串行执行，逐条写入历史。单条模板及展开结果各限 256 KiB，整批展开后限 4 MiB，MCP 单行及工作台 API 请求各限 12 MiB（含 JSON 封装和转义）。附件分片上传，每次请求的附件合计最多 64 MiB。单次超时 1–120000 毫秒。中途失败不会回滚已经发出的请求。
- 每次最多保留 1 MiB 解压后的响应预览，文本按 UTF-8 显示，截断见 `truncated`。无法解析的疑似 JSON 会被遮盖。MCP 默认返回正文前 16384 字符，可用 `get_run` 携带 `offset: response.next_offset` 继续读取，`body_limit` 最大 65536。批量结果只返回摘要。

## 开发

```sh
cargo fmt --all --check
for script in ui/*.js; do node --check "$script" || exit 1; done
cargo clippy --locked --release --all-targets -- -D warnings
cargo test --locked --release
```

测试使用临时数据库与本机回环服务。数据库结构见 [001_initial.sql](src/store/001_initial.sql)、[002_testing.sql](src/store/002_testing.sql) 和 [003_delivery.sql](src/store/003_delivery.sql)，查询与参数占位符见 [sql.rs](src/store/sql.rs) 和 [reports.rs](src/store/reports.rs)。Windows 桌面使用 Wry 和系统 WebView2，界面采用原生 HTML、CSS、JavaScript；MCP 和界面都调用 `src/app.rs`。工作台布局和独立 MCP 入口参考了 [DBX](https://github.com/t8y2/dbx) 和 [Motty](https://github.com/t8y2/motty)。
