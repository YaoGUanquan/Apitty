# Apitty

用一个 Rust 可执行文件测试 HTTP 接口。可以打开工作台手动调试，也可以让 Codex 等 MCP 客户端直接运行请求。两个入口共用本地 SQLite 数据，关闭窗口后模型仍能独立工作。

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/dark.png">
  <img src="docs/workbench.png" alt="Apitty 工作台：向本地示例发送 JSON 请求，检查参数、响应与断言">
</picture>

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

## 接入 Codex

将程序放在固定位置。打开 **MCP** 面板，复制当前路径对应的注册命令到 PowerShell 执行一次。也可以在项目根目录运行：

```powershell
codex mcp add apitty -- (Resolve-Path .\target\release\apitty.exe).Path mcp
codex mcp get apitty
```

在加载新配置的会话里，可以直接说：

> 用 Apitty 向 `http://127.0.0.1:8090/echo` 发送 POST 请求，JSON 为 `{"project":"Apitty"}`。检查状态码 200、返回的 `/body/project` 为 `Apitty`。保存到“本地回归”分组，再运行该分组，列出每条结果和历史编号。

上面的例子需要先启动 `apitty serve 8090`。测试自己的接口时换成目标地址即可。其他支持 stdio 的客户端可以复制工作台中的 JSON 配置。删除 Codex 注册使用 `codex mcp remove apitty`。

## 请求与测试

下面是 `save_request` 的参数，也是 `send_request` 可直接使用的模板结构。先用 `save_environment` 保存 `{"name":"本地","variables":{"base_url":"http://127.0.0.1:8090"}}`，然后在执行时指定 `"environment":"本地"`。

```json
{
  "request": {
    "collection": "本地回归",
    "name": "创建用例",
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

支持 GET、POST、PUT、PATCH、DELETE、HEAD、OPTIONS；请求体可选 `json`、`text` 或已编码的 `form` 字符串。参数和请求头是字符串映射。`{{变量名}}` 可用于地址、参数值、请求头值及正文；JSON 变量放在双引号内。断言采用 JSON Pointer 路径，例如 `/items/0/id`。未指定状态码时要求 2xx，所有断言都满足才通过。工具调用成功并不等于测试通过。

## 数据边界

- `APITTY_DATA_DIR` 可指定工作区。默认数据库在系统本地应用数据目录的 `Apitty/apitty.sqlite3`，Windows 为 `%LOCALAPPDATA%\Apitty\apitty.sqlite3`。模板、环境、历史为本地明文数据。历史保留最近 500 次。
- 认证头写作 `Bearer {{token}}`，在临时变量或调用的 `variables` 中提供值。临时值覆盖环境同名变量。`token`、`api_key`、`password` 等常见敏感名称会触发脱敏；普通变量展开后会进入历史。任意文本、非标准字段和重新编码的秘密不能保证识别，避免提交含密钥的请求名、正文、断言和日志。
- 只接入受信任的 MCP 客户端。默认可访问本机网络能到达的 HTTP(S) 地址。要限制目标，在对应进程设置 `APITTY_ALLOWED_ORIGINS`，如 `https://api.example.org,http://127.0.0.1:8090`。按协议、主机、端口匹配，不跟随重定向，不使用系统代理，不关闭证书验证。
- 每批 1–50 条，整批预检后串行执行，逐条写入历史。单条模板及展开结果各限 256 KiB，整批展开后限 4 MiB，MCP 单行及工作台请求各限 2 MiB。单次超时 1–120000 毫秒。中途失败不会回滚已经发出的请求。
- 每次最多保留 1 MiB 解压后的响应预览，文本按 UTF-8 显示，截断见 `truncated`。无法解析的疑似 JSON 会被遮盖。MCP 默认返回正文前 16384 字符，可用 `get_run` 携带 `offset: response.next_offset` 继续读取，`body_limit` 最大 65536。批量结果只返回摘要。

## 开发

```sh
cargo fmt --all --check
node --check ui/app.js
cargo clippy --locked --release --all-targets -- -D warnings
cargo test --locked --release
```

测试使用临时数据库与本机回环服务。初始化结构见 [001_initial.sql](src/store/001_initial.sql)，查询与参数占位符见 [sql.rs](src/store/sql.rs)。Windows 桌面使用 Wry 和系统 WebView2，界面采用原生 HTML、CSS、JavaScript；MCP 和界面都调用 `src/app.rs`。工作台布局和独立 MCP 入口参考了 [DBX](https://github.com/t8y2/dbx) 和 [Motty](https://github.com/t8y2/motty)。
