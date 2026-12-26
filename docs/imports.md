# 导入接口与维护文档

Apitty 把外部接口定义转换成可编辑的请求模板。**预览**只检查转换结果；**导入**把支持的模板一次性追加到本地工作区。两步都不会发送请求、执行脚本、读取源文件引用或下载外部资源。重复导入会新增副本。

## 在工作台导入

1. 从 Apifox 导出项目 JSON，或从 Postman 导出 Collection v2.1 JSON。已有 OpenAPI 或 Swagger 文档时，可以直接使用 JSON / YAML。
2. 点击侧栏的 **导入接口**，选择文件后会自动预览。也可以把内容粘贴进文本框，再点击 **预览**。
3. 可选填 **基础地址** 和 **目标分组**。基础地址用于相对路径；对 OpenAPI，它会替代文档中的服务器地址。目标分组会覆盖所有来源分组。改动后重新预览。
4. 核对接口数量、方法、地址及跳过原因，再点 **导入**。在 **请求集** 打开新模板，按需补充环境变量、附件、鉴权和断言，保存后再发送。

可以用下面的本地示例试一遍：先启动 `apitty serve 8090`，打开 `http://127.0.0.1:8090/`，将以下内容粘贴到导入框，基础地址填 `http://127.0.0.1:8090`。导入 **本地示例 / 回显测试** 后点击发送，响应中的 `query.lang` 应为 `zh`。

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

## 编辑、预览与导出

打开模板的 **文档** 页，填写接口说明、参数说明和响应示例。参数名可用 `path.id`、`query.lang`、`header.Accept`、`body.title`、`field.color`、`file.avatar` 区分位置。文档随模板保存，不参与发送。

**预览与导出** 使用当前编辑内容，支持复制 Markdown 或下载 `.md`。**导出分组** 只读取该分组已保存的模板；先保存可让最新改动进入分组文档。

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
