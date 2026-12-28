# 导入接口与维护文档

Apitty 把外部接口定义转换成可编辑的请求模板。**预览**只检查转换结果；**导入**把支持的模板一次性追加到本地工作区。两步都不会发送请求、执行脚本、读取源文件引用或下载外部资源。重复导入会新增副本。

## 在工作台导入

1. 从 Apifox 导出项目 JSON，或从 Postman 导出 Collection v2.1 JSON。已有 OpenAPI 或 Swagger 文档时，可以直接使用 JSON / YAML。
2. 点击侧栏的 **导入数据**，选择 **自动识别** 或指定来源格式。选择文件后会自动预览，也可粘贴内容后点 **预览**。如果识别结果与指定格式不同，切换到对应卡片后重新预览。
3. 工作台默认勾选 **使用环境前置 URL**。单一来源时，预览建议一个 `base_url`，保留原路径前缀和参数。导入不会写入环境。多个来源或存在变量冲突时检查提示，避免给不同主机共用一个地址。要保留原网址或手动填 **基础地址**，先取消勾选；手填地址用于相对路径，且会替代 OpenAPI 的服务器地址。**目标文件夹** 可覆盖所有来源分组。改动后重新预览。
4. 核对接口数量、方法、地址及跳过原因，再点 **导入**。在 **请求集** 打开新模板，按需补充环境变量、附件、鉴权和断言，保存后再发送。

可以用下面的本地示例试一遍：先启动 `apitty serve 8090`，打开 `http://127.0.0.1:8090/`，将以下内容粘贴到导入框，在当前环境中把前置 URL 设为 `http://127.0.0.1:8090`。导入 **本地示例 / 回显测试** 后点击发送，响应中的 `query.lang` 应为 `zh`。

```yaml
openapi: 3.0.3
info: {title: 本地示例, version: "1"}
paths:
  /echo:
    get:
      summary: 回显测试
      description: 检查请求参数能否正常传递。
      parameters:
        - name: lang
          in: query
          description: 语言
          schema: {type: string, default: zh}
      responses:
        "200":
          description: 返回实际收到的参数
          content:
            application/json:
              example: {method: GET, query: {lang: zh}, body: null}
```

## 通过 MCP 导入

先按 [接入说明](../README.md#接入-codex) 注册 Apitty。可以直接让客户端完成操作：

> 读取工作区中的 `openapi.yaml`，用 Apitty 的 `preview_import` 预览，把目标分组设为“本地回归”。列出跳过项、待补全项和转换警告。若没有跳过项且分组没有重复模板，使用相同参数调用 `import_collection`，返回新模板编号，先不要发送请求。

MCP 工具接收文档**内容**，不接受文件路径。文件由客户端读取。以下是 `preview_import` 和 `import_collection` 共用的一组参数，使用内联 Postman 集合：

```json
{
  "document": {
    "info": {
      "name": "本地示例",
      "schema": "https://schema.getpostman.com/json/collection/v2.1.0/collection.json"
    },
    "item": [
      {
        "name": "回显测试",
        "request": {"method": "GET", "url": "/echo?lang=zh"}
      }
    ]
  },
  "base_url": "http://127.0.0.1:8090",
  "collection": "本地回归"
}
```

- `document` 必填，可传对象或完整 JSON / YAML 字符串。`base_url` 和 `collection` 可省略。没有服务器地址的相对路径使用 `{{base_url}}`，运行时由环境或本次变量提供。
- `count` 是可导入数，`items` 含方法、地址摘要、分组、`needs_input` 和 `missing_files`。`needs_input` 标识缺少附件或空 multipart 表单，其他变量仍需自行核对。`warnings` 汇总转换提示，`skipped` 统计跳过项，`skipped_items` 列出前 50 个跳过项的转换序号和原因。
- 导入成功后，`imported` 表示实际写入数，`ids` 与 `items` 一一对应。用 `get_request` 读取详情。例如新编号为 `27`，则传 `{"id":27}`。需要测试时可按同样参数调用 `send_request`；多条用 `run_batch` 传 `ids`。文档里的响应示例不会自动成为断言。
- 文件型模板只保存字段说明。工作台中选择对应文件；MCP 中先用 `upload_attachment` 获得本地附件编号，再在模板的 `files` 填写对应的 `id`、`filename`、`field`，并移除已补齐的 `missing_files` 项。二进制请求只接受一个文件。附件未补齐或 multipart 表单为空时，发送会被拒绝。

## 环境与前置地址

选择环境后点击地址栏前面的按钮，给环境配置 `base_url`，例如 `https://qa.example.org:8443/api/`。后面只填 `/orders/{{id}}`，变量 `id` 为 `42` 时发送到 `https://qa.example.org:8443/api/orders/42`。把同一模板切到另一个环境会使用该环境的地址。前置 URL 只包含 HTTP(S) 协议、主机、可选端口和路径前缀。查询参数放在接口上；凭据使用临时变量。原有完整 URL 和自定义变量模板不改写。

MCP 的 `preview_import` 和 `import_collection` 使用相同参数，加 `use_base_url:true` 可启用上述转换。检查 `base_urls` 和 `warnings` 后再导入；省略此选项沿用旧行为。若源地址包含 `/api`，转换保留的路径也会带 `/api`，此时环境只填建议的源地址，避免添加两次前缀。

## 导回 Apifox 和 Postman

1. 保存请求后打开侧栏 **导出数据**，选择 **Apifox** 或 **Postman**，再选择当前接口的已保存版本或整个文件夹。点击 **预览**，核对接口参数、字段说明、响应示例和转换提示。变更范围或格式后需要重新预览。
2. 点击 **保存文件**。默认用[其他导出目录](outputs.md)，也可以本次另存为或由浏览器下载。
3. 两种目标均生成 Postman Collection 2.1 JSON。Postman 选择 **Import**；Apifox 选择项目的 **导入数据 → Postman**，不要选 Apifox 项目备份格式。导入后给目标工具配置 `base_url`、路径变量和鉴权信息。

MCP 调用 `export_collection`，先预览 `document` 和 `warnings`，再加 `save:true` 保存并读取 `file.path`。需要原始 JSON 字符串时可加 `raw:true` 读取 `content`。一次只能选一种来源：

```json
{"format":"apifox","collection":"本地回归","save":true}
```

```json
{"format":"postman","request_id":27}
```

每次最多 50 个请求、2 MiB。只交换接口模板和示例，环境值、鉴权、断言、前后置脚本与超时设置不随集合迁移。附件只保留空文件字段，需要在目标工具重新选择。正文内部参数说明无法全部映射到 Postman 表格；如需结构化响应规范，使用[契约文档的 OpenAPI 导出](contracts.md)。

## 编辑、预览与导出

打开模板的 **文档** 页，填写接口说明、参数说明和响应示例。参数名可用 `path.id`、`query.lang`、`header.Accept`、`body.title`、`field.color`、`file.avatar` 区分位置。文档随模板保存，不参与发送。

在 **导出数据 → Markdown** 中可选择当前编辑内容、已保存接口或整个文件夹，预览后可复制 Markdown 或保存 `.md`。原有的 **预览与导出** 快捷入口使用当前编辑内容，**导出分组** 只读取该分组已保存的模板；先保存可让最新改动进入分组文档。

MCP 的 `export_markdown` 接受下列参数之一，返回 `count` 和 `markdown`：

| 来源 | 参数示例 |
| --- | --- |
| 已保存的模板 | `{"id":27}` |
| 已保存的分组 | `{"collection":"本地回归"}` |
| 临时草稿 | `{"request":{"name":"回显测试","url":"{{base_url}}/echo","description":"回显参数","parameter_docs":{"query.lang":"语言"},"response_example":"{\"ok\":true}"}}` |

编辑已有模板时，先用 `get_request` 取回完整的 `request`，修改 `description`、`parameter_docs`、`response_example` 后，调用 `save_request` 传入原 `id` 和完整 `request`。保存操作会替换整条模板。

## 支持范围与限制

| 来源 | 转换行为 |
| --- | --- |
| Apifox 项目 | 读取 `apiCollection`、嵌套目录、路径与请求参数、受支持的请求正文和首个响应示例。只有结构定义时可能需要手动补正文。 |
| Postman Collection 2.x | 读取文件夹、URL、请求头、启用的查询参数、路径变量、原始正文、表单与文件字段。跳过禁用字段，重名参数只保留最后一个。 |
| OpenAPI 3 / Swagger 2 | 读取 `paths` 中支持的 HTTP 方法、第一项标签、参数、请求示例与优先选取的 2xx 响应示例。优先 JSON 媒体类型。仅展开文档内的 `$ref`，不展开外部或循环引用。 |

不迁移环境、前后置脚本、独立测试用例和鉴权方案。请从源文档中移除真实凭据。常见敏感请求字段会改成临时变量，JSON 响应示例中的敏感字段会置空；自由文本、说明和自定义字段仍需自行检查。导出前核对预览，附件内容及其本地引用不会写入 Markdown。

单份源文档最多 2 MiB、最多导入 500 个模板，每个模板最多 256 KiB，转换后合计最多 4 MiB。响应示例超过 64 KiB 时忽略。YAML 不支持别名。MCP 还受单行消息上限约束，包含 JSON 封装和转义开销。过大的文档可按目录或标签拆分。分组 Markdown 导出支持 1–50 个已保存接口，单次输出最多 1 MiB。
