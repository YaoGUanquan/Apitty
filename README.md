# Apitty

> 用 Rust 编写的本地 API 工作台，支持接口调试、批量回归、提测与复测。

Apitty 把 **Windows 桌面工作台、浏览器界面和 MCP 服务** 打包在一个可执行文件里。你可以在工作台调通一个接口，让 Codex 按同一份请求模板跑回归，再由测试人员打开报告，补录人工检查结果。请求、环境和报告保存在本机的 SQLite 工作区。

**[下载 Windows x64 版](https://github.com/YaoGUanquan/Apitty/releases/latest)** · [快速开始](#快速开始) · [功能指南](#功能指南) · [接入 Codex](#接入-codex) · [提测与复测](docs/delivery.md) · [更新与备份](docs/workspace.md)

## 界面预览

点击截图查看原图。以下示例使用 `main` 分支构建的工作台和本地测试数据。

<table>
  <tr>
    <td width="50%">
      <a href="https://github.com/YaoGUanquan/Apitty/raw/main/docs/workbench.png">
        <img src="docs/workbench.png" width="440" alt="工作台中编辑 JSON 请求并查看本地回显结果">
      </a>
      <p align="center"><b>1. 调试接口</b><br>发送订单 JSON，核对回显内容和耗时</p>
    </td>
    <td width="50%">
      <a href="https://github.com/YaoGUanquan/Apitty/raw/main/docs/import.png">
        <img src="docs/import.png" width="440" alt="从 OpenAPI 文档预览可导入的接口列表">
      </a>
      <p align="center"><b>2. 导入接口</b><br>从 OpenAPI 文档预览 6 个订单与物流接口</p>
    </td>
  </tr>
  <tr>
    <td width="50%">
      <a href="https://github.com/YaoGUanquan/Apitty/raw/main/docs/dark.png">
        <img src="docs/dark.png" width="440" alt="深色工作台中的请求分组与批量测试结果">
      </a>
      <p align="center"><b>3. 批量回归</b><br>在同一环境运行 12 个请求，逐条查看结果</p>
    </td>
    <td width="50%">
      <a href="https://github.com/YaoGUanquan/Apitty/raw/main/docs/delivery.png">
        <img src="docs/delivery.png" width="440" alt="结果与复测页面中的提测报告和用例明细">
      </a>
      <p align="center"><b>4. 提测与复测</b><br>HTTP 返回 200，支付状态却与预期不符</p>
    </td>
  </tr>
</table>

## 亮点

- **一次保存，多处执行**：在工作台保存请求，切换环境或通过 MCP 按编号运行。MCP 可独立启动，无需打开桌面窗口。
- **检查业务结果**：除了 HTTP 状态码，还能验证响应中的字段、文本和耗时。即使接口返回 `200`，字段值不符也会判为失败。
- **从提测到复测**：先预览影响范围和写操作，确认后执行。修复后可只重跑失败用例和必要的前置步骤，对照上次结果。
- **从流量还原请求**：从代理记录或 HAR 中挑出一条 HTTP 请求，转成模板，补上断言后保存为回归用例。

## 支持的格式

| 来源 | 可以读取 | 可以导出 |
| --- | --- | --- |
| [Apifox 与 Postman](docs/imports.md) | Apifox 项目 JSON、Postman Collection 2.x | Postman Collection 2.1 JSON，两种工具均可导入 |
| [接口文档](docs/contracts.md) | OpenAPI 3、Swagger 2 的 JSON 或 YAML 文档可导入为请求 | Markdown、OpenAPI JSON |
| [流量记录](docs/traffic.md) | HAR、PCAP、PCAPNG、Wirefin 会话 | 有 HTTP 请求内容的记录可导出为 HAR |
| [提测与验收](docs/delivery.md) | 测试计划和用例数据 | Markdown 报告、JSON 结果、脱敏证据包 |

导入接口时会先预览转换结果。环境值、鉴权方案和前后置脚本不会随集合迁移，详见[格式支持与转换限制](docs/imports.md#支持范围与限制)。

## 功能指南

- **[请求调试](docs/requests.md)**：按分组管理接口，切换环境和前置 URL，编辑查询参数、请求头及正文。支持 JSON、XML、表单、[二进制文件和 multipart 上传](docs/attachments.md)。
- **[批量回归](docs/requests.md#在工作台发送和保存)**：勾选已保存的请求，检查状态码、耗时、文本和 JSON 字段。可在历史中回看响应，也可[批量清理选中的条目](docs/requests.md#批量删除)。
- **[契约与用例](docs/contracts.md)**：从接口定义或运行记录生成文档草稿，保留人工说明，对比版本差异，生成待审阅的测试用例。
- **[场景与权限](docs/scenarios.md)**：把上一步的响应字段传给下一步，检查业务状态，按不同角色验证访问权限。
- **[提测与复测](docs/delivery.md)**：组合自动用例和人工验收项，记录缺陷和证据，按失败项复测。可分别设置[报告、文档和导出文件的保存位置](docs/outputs.md)。
- **接口设计**：点标签栏的 **+** 新建 HTTP 接口、数据模型或 Markdown，也可用快捷请求直接调试。已保存接口默认展示文档，切换 **编辑 → 说明与示例** 可维护说明。**Mock** 使用响应示例做本地预览，不会启动网络服务。
- **组件库**：在请求集侧栏保存 JSON 示例模型、响应组件、鉴权组件和接口说明模板。打开资源可将内容复制到当前草稿，确认并保存接口后生效。后续修改组件不会改写已有接口。鉴权使用 `Bearer {{token}}` 等临时变量引用。
- **[自动化测试](docs/testing.md)**：管理用例、场景和测试套件，查看每个用例最近的运行结果。可运行批量、压力、黑盒和[本地白盒测试](docs/runner.md)，也能导入覆盖率报告。
- **[流量分析](docs/traffic.md)**：按地址、请求方法、状态码或耗时筛选会话，查看时间线。HTTPS 隧道仅记录连接信息。
- **[AI 助手](docs/assistant.md)**：在工作台配置模型，审阅工具参数并确认执行；也可以通过 [MCP 接入 Codex](#接入-codex)。

## 快速开始

Windows x64 用户可从 [GitHub Releases](https://github.com/YaoGUanquan/Apitty/releases/latest) 下载 `apitty-windows-x86_64.exe`，双击启动。升级已有工作区前，请先[退出旧进程并备份数据](docs/workspace.md#升级旧工作区)。要使用 `main` 上尚未发布的功能，请从源码构建。

### 发送第一条请求

1. 点击左侧 **本地示例 → 提交 JSON**，再点 **发送**（`Ctrl+Enter`）。示例请求发往工作台自己的 `/echo`。
2. 在响应区查看 `200` 和返回的 `body.hello`。打开 **断言**，确认值为 `Apitty`。
3. 按 `Ctrl+S` 保存请求。再保存一条 **查询参数**，点 **批量测试**，勾选两条请求一起运行。

桌面默认使用随机端口。重启后要继续使用已保存的 `/echo` 地址，可以用 `serve 8090` [固定端口](docs/workspace.md#启动方式)。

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

## 接入 Codex

将程序放在固定位置，打开工作台的 **设置 → 连接 MCP**，复制注册命令到 PowerShell 执行一次。v0.2.2 的 **MCP** 入口在顶栏。如果保留上述源码构建路径，也可以在项目根目录运行：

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
