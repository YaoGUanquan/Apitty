# Apitty

> 用一个 Rust 可执行文件调试 HTTP 接口、运行回归测试，并把验收报告交给 QA。

你可以在 Windows 桌面或浏览器中编辑请求，也可以让 Codex 等客户端通过 MCP 调用 Apitty。工作台、内置 AI 助手和 MCP 共用本地 SQLite 工作区。开发者通过 MCP 发起提测后，测试人员可以在同一工作区按报告编号补录人工检查结果。

[快速开始](#快速开始) · [接入 Codex](#接入-codex) · [功能指南](#功能指南) · [提测与复测](docs/delivery.md) · [更新与备份](docs/workspace.md)

## 界面预览

点击图片查看原图。以下是 0.2.0 的本地回显示例。

<table>
  <tr>
    <td width="50%">
      <a href="docs/workbench.png"><img src="docs/workbench.png" width="480" alt="浅色工作台：发送 JSON 请求，检查回显正文和断言"></a>
      <p align="center"><b>浅色主题</b> · 请求编辑与响应检查</p>
    </td>
    <td width="50%">
      <a href="docs/dark.png"><img src="docs/dark.png" width="480" alt="深色工作台：请求集、调试标签和右侧 AI 助手"></a>
      <p align="center"><b>深色主题</b> · 请求集与 AI 助手</p>
    </td>
  </tr>
</table>

## 亮点

- **一次保存，多处执行**：在工作台保存请求，切换环境或通过 MCP 按编号运行。MCP 可独立启动，无需打开桌面窗口。
- **检查业务结果**：除了 HTTP 状态码，还能验证响应中的字段、文本和耗时。即使接口返回 `200`，字段值不符也会判为失败。
- **从提测到复测**：先预览影响范围和写操作，确认后执行。修复后可只重跑失败用例和必要的前置步骤，对照上次结果。
- **复用现有接口资料**：从 Apifox、Postman、OpenAPI 或 Swagger 导入模板，也能将流量记录转为可编辑的请求。

## 快速开始

已有 Windows 程序时，双击 `apitty.exe` 即可。可在 [GitHub Releases](https://github.com/YaoGUanquan/Apitty/releases) 查看正式版；如果没有发布包，请按下面的步骤构建。升级已有工作区前，请先[退出旧进程并备份数据](docs/workspace.md#升级旧工作区)。

### 从源码构建

需要稳定版 Rust（2024 edition）和 C/C++ 工具链。Windows 使用 MSVC 和 Windows SDK，桌面窗口还需 WebView2 运行时。界面随程序编译，无需安装前端依赖。

```sh
git clone https://github.com/YaoGUanquan/Apitty.git
cd Apitty
cargo build --locked --release
```

| 入口 | 在项目根目录运行 | 如何使用 |
| --- | --- | --- |
| Windows 桌面 | `.\target\release\apitty.exe` | 直接打开工作台 |
| Windows 浏览器 | `.\target\release\apitty.exe serve 8090` | 打开 `http://127.0.0.1:8090/` |
| Linux 浏览器 | `./target/release/apitty serve 8090` | 打开同一地址，按 `Ctrl+C` 停止 |
| MCP 客户端 | 给可执行文件传入 `mcp` 参数 | 客户端通过标准输入输出启动服务，不监听端口 |

### 发送第一条请求

1. 点击左侧 **本地示例 → 提交 JSON**，再点 **发送**（`Ctrl+Enter`）。示例请求发往工作台自己的 `/echo`。
2. 在响应区查看 `200` 和返回的 `body.hello`。打开 **断言**，确认值为 `Apitty`。
3. 按 `Ctrl+S` 保存请求。再保存一条 **查询参数**，点 **批量测试**，勾选两条请求一起运行。

桌面默认使用随机端口。要在重启后重复使用已保存的 `/echo` 地址，可用上面的 `serve 8090` 固定端口。管理本地示例和历史记录见[批量删除](docs/requests.md#批量删除)。

## 接入 Codex

将程序放在固定位置，打开工作台的 **MCP** 面板，复制注册命令到 PowerShell 执行一次。如果保留上述源码构建路径，也可以在项目根目录运行：

```powershell
codex mcp add apitty -- (Resolve-Path .\target\release\apitty.exe).Path mcp
codex mcp get apitty
```

先按上表启动 `serve 8090`，然后在加载新配置的会话中试试：

> 用 Apitty 向 `http://127.0.0.1:8090/echo` 发送 POST 请求，JSON 为 `{"project":"Apitty"}`。检查状态码 200、返回的 `/body/project` 为 `Apitty`。保存到“本地回归”分组，用新请求的编号做一次批量测试，列出结果和历史编号。

测试自己的服务时直接换成目标地址，无需启动示例服务。其他支持 stdio 的客户端可复制 **MCP** 面板中的 JSON 配置。用 `tools/list` 查看全部工具，或查阅[参数示例](docs/requests.md#通过-mcp-保存和发送)。移除 Codex 注册用 `codex mcp remove apitty`。

<details>
<summary>更多示例：预览提测、导入集合、运行压测</summary>

> 用 Apitty 预览 qa 环境的订单回归计划，构建版本为 v2。确认后执行，告诉我业务失败、待人工项和报告路径。

> 用 Apitty 预览这份 Postman 集合，列出无法转换的项目和需要补的变量。确认后导入“订单回归”，为每个接口写说明，导出 Markdown。

> 对已保存的本地回显接口做 20 次压测，并发 2，每秒最多启动 5 次。用同一进程轮询到结束，给出通过数、失败数、P95、状态码分布和报告编号。

</details>

## 功能指南

| 你想做什么 | 工作台入口 | 操作指南 |
| --- | --- | --- |
| 调试接口、切换环境、设置请求头和断言 | 请求集 → 请求编辑器 | [请求与批量回归](docs/requests.md) · [文件上传](docs/attachments.md) |
| 导入已有接口，导回 Apifox 或 Postman | 导入接口 / 文档 | [格式支持与转换限制](docs/imports.md) |
| 维护接口文档，按变更生成回归用例 | 提测 → 契约文档 | [契约与用例](docs/contracts.md) |
| 串联多步请求，检查角色权限 | 提测 → 场景与权限 | [场景与权限回归](docs/scenarios.md) |
| 发起提测，补录人工结果，复测失败项 | 提测 → 结果与复测 | [完整验收示例](docs/delivery.md) · [报告保存位置](docs/outputs.md) |
| 运行黑盒用例、压测或本地项目测试 | 测试中心 | [压测与覆盖率](docs/testing.md) · [白盒测试](docs/runner.md) |
| 分析代理、HAR、PCAP/PCAPNG 和 Wirefin 流量 | 流量 | [筛选与转为请求](docs/traffic.md) |
| 在工作台内用自然语言调用工具 | AI 助手 → 模型设置 | [模型配置和执行确认](docs/assistant.md) |

## 工作区与数据安全

模板、环境、历史和报告以明文存放在本机。认证头建议写成 `Bearer {{token}}`，发送时用临时变量传入密钥。只接入受信任的 MCP 客户端；需要限制可访问的接口时，在对应进程设置 `APITTY_ALLOWED_ORIGINS`。

[工作区指南](docs/workspace.md) 介绍 `APITTY_DATA_DIR`、便携模式、更新、数据留存和请求限制。

## 项目结构

| 目录或文件 | 职责 |
| --- | --- |
| [src/app.rs](src/app.rs) · [src/app/](src/app/) | 启动、工具分发、测试、契约、提测和报告 |
| [src/http.rs](src/http.rs) · [src/traffic/](src/traffic/) | HTTP 请求、响应检查和流量处理 |
| [src/store/](src/store/) | SQLite 结构、请求、历史与报告存储 |
| [src/server.rs](src/server.rs) · [ui/](ui/) | 本机服务、Windows Wry / WebView2 窗口和 HTML、CSS、JavaScript 界面 |
| [src/mcp.rs](src/mcp.rs) · [src/mcp/tools.rs](src/mcp/tools.rs) | MCP 消息处理与工具定义 |
| [tests/](tests/) | 临时工作区与本机回环服务的集成测试 |

### 开发检查

在 Bash 中运行与 [CI](.github/workflows/ci.yml) 对应的检查：

```sh
cargo fmt --all --check
for script in ui/*.js; do node --check "$script" || exit 1; done
cargo clippy --locked --release --all-targets -- -D warnings
cargo test --locked --release
```

数据库结构见 [001_initial.sql](src/store/001_initial.sql)、[002_testing.sql](src/store/002_testing.sql) 和 [003_delivery.sql](src/store/003_delivery.sql)，查询与参数占位符见 [sql.rs](src/store/sql.rs) 和 [reports.rs](src/store/reports.rs)。发布步骤见 [Windows x64 发布手册](docs/release.md)。

工作台布局和独立 MCP 入口参考了 [DBX](https://github.com/t8y2/dbx) 和 [Motty](https://github.com/t8y2/motty)。
