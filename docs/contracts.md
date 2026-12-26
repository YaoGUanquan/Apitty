# 契约文档、用例和提测

接口契约说明后端接受哪些输入、返回哪些字段。打开 **提测与验收 → 契约文档**，用一个固定的「契约来源」名称保存同一项目的多次变更。不同项目可用不同名称。工作台与 MCP 使用同一工作区时，共享文档、用例和版本。

## 从本地示例开始

1. 创建测试环境 `demo`，变量 `base_url` 填当前 Apitty 工作台的本机地址，例如 `http://127.0.0.1:39786`，端口以实际服务为准。无需尾部斜杠。
2. 在「同步预览」输入新来源 `Echo`，粘贴下面的 YAML，点「预览变更」。此时不会保存版本或发起测试。确认 `GET /echo` 已勾选，再点「采纳选中变更」。
3. 在「文档与版本」补充用途、业务码、认证要求和字段备注，例如 `response/method=本次请求方法`。点「保存说明」创建新版本。可切换旧版本或对比字段变化。选择 Markdown 或 OpenAPI JSON，点「预览整份文档」→「保存到文档目录」。保存位置在 [设置 · 存储位置](outputs.md) 的「接口文档」中配置。
4. 在「测试用例」点「生成候选用例」。先选择「正常」用例，检查预期 HTTP 为 `200`。展开「输入参数与业务断言」，可再加一条 `/method`、文本、`GET`。勾选「已确认」和「保存」，点「保存勾选用例」。
5. 点「加入 QA 计划」，填写计划名称、环境和构建版本，保存版本。预览提测范围、请求数和文件目录，确认执行后在「结果与复测」展开用例，查看状态码、业务断言和响应结构。接口文档与测试报告可分别配置目录。
6. 在「测试用例 → 校验已有运行」填报告中的运行编号和用例编号。对照历史校验不会再发送请求；请求模板或断言不同的历史记录不能代替本版本用例。

```yaml
openapi: 3.0.3
info: {title: Echo, version: '1'}
paths:
  /echo:
    get:
      operationId: echo
      summary: 回显请求方法
      parameters:
        - name: quantity
          in: query
          required: true
          schema: {type: integer, minimum: 1, maximum: 10, example: 5}
      responses:
        '200':
          description: 回显成功
          content:
            application/json:
              schema:
                type: object
                required: [method]
                properties:
                  method: {type: string, enum: [GET]}
```

示例里的 `quantity` 可生成缺失、空值、最小值 `1`、最大值 `10`、越界值 `0` 和 `11` 等候选。内置 `/echo` 只回显输入，不强制数量范围。异常输入的预期状态和业务码应根据实际后端约定填写。查询参数中的 `null` 是文本，JSON 请求体中的 `null` 才是空值。

## 更新已有契约

- 也可从已保存的请求编号、最多 10 条历史运行或二者生成草稿。示例只记录已观察到的数据，无法确定的类型、必填性或业务规则标记为「待补充」。导入 OpenAPI 时，可附上方法和路径一致的模板及运行编号。
- 同一来源再次导入，按 `operationId`、方法与路径匹配。遇到同名、改路径或匹配冲突，手动选择已有接口或另存为新接口。未出现在新文档中的接口需明确勾选才会移除，旧版本可继续查看。切换路径或方法时，旧用例会退回待确认。
- 再次生成时只展示候选，保留原有人工输入和断言。「只看变化」便于检查新增、变更和本次未生成的用例。可采纳新输入再确认，或显式移除旧用例。未确认的用例会在提测时标记阻塞。计划保存的是当时的用例和契约版本，更新契约后要重新核对计划。
- 同一计划中绑定契约的用例须来自同一来源和版本，可以与普通请求、手工检查混用。选错版本时预览会提示；要在提测时同步同一来源的新契约，用下方的 `update`。复测默认沿用上次执行时的契约版本。

## 通过 MCP 自动化

以下编号均为示例，实际使用时取工具返回值。所有写入都应传入刚预览或读取的 `base_version`；遇到版本冲突先重新读取。

| 操作 | 工具与参数 |
| --- | --- |
| 预览 | `contract_preview` 传 `source` 和 `document`（OpenAPI 对象或 JSON/YAML 文本），也可传 `request_id`、`run_ids` 或已有 `operation_id`。 |
| 应用 | `contract_apply` 重传预览输入，再传 `base_version` 和 `selections`。例如 `[{"index":0,"notes":"回显方法"}]`。冲突项指定 `target_id` 或 `create:true`；移除需 `retire:true`。 |
| 查看 | `contract_list` 列来源，传 `source` 时列版本；`contract_get` 传 `source`、可选 `version` 和 `operation_id`；`contract_diff` 传 `source`、`base_version` 和 `version`。 |
| 导出 | `contract_export` 传 `{"source":"Echo","format":"markdown","save":true}`。`format` 也可选 `openapi`，省略 `save` 只预览。 |
| 生成 | `contract_generate` 传 `{"source":"Echo","operation_id":"op1","rules":["normal"],"limit":1}`，核对返回的 `cases`、`changes` 和 `capped`。 |
| 保存 | `contract_save_cases` 传 `{"source":"Echo","operation_id":"op1","base_version":1,"rules":["normal"],"cases":[{"id":"替换为候选编号","confirmed":true}]}`。沿用生成时的规则筛选。要改输入或断言，传完整的候选 `request`，例如修改其 `expect.json_equals` 为 `{"/method":"GET"}`。 |
| 查看覆盖 | `contract_plan` 传 `source`、可选 `version` 和 `operation_id`，查看已保存用例 `cases` 和未覆盖接口 `uncovered`。 |
| 历史复核 | `contract_check` 传 `source`、`version`、`operation_id`、`case_id` 和 `run_id`。检查 `passed`、`checks` 和 `schema_checks`。 |

已有确认用例后，可直接把契约交给 `qa_preview`。下面的例子以 v2 为基准，在同一批次更新说明、执行测试并输出文件：

```json
{
  "execution": "echo-3-run-1",
  "environment": "demo",
  "build": "echo-3",
  "contract": {
    "source": "Echo",
    "version": 2,
    "update": {
      "source": "Echo",
      "base_version": 2,
      "operation_id": "op1",
      "selections": [{"index": 0, "notes": "返回当前请求方法"}]
    }
  },
  "documents": true,
  "reports": true
}
```

`update` 使用与 `contract_apply` 相同的输入。只跑已有版本时省略它。预览不会创建版本、历史或导出文件。检查预览中的变更、阻塞项、写操作和目录，确认后把相同参数以及预览返回的 `confirm` 交给 `qa_run`。传 `wait:true` 可等待结果；异步运行用 `qa_report` 查询。检查 `passed`、`counts` 和文件保存结果。相同 `execution` 用于查询或重试同一次提交；新一轮复测要用新的编号。

## 支持范围

- 导入 OpenAPI 3.x JSON/YAML，单份最多 2 MiB，每个来源最多 100 个接口，展开后的版本数据最多 4 MiB。仅解析文档内部引用，外部引用、服务器地址、回调和脚本不会执行。请在本地预览中检查脱敏后的示例和说明。
- 每个接口最多保存 50 条用例。候选支持查询参数、请求头、路径变量和 JSON 对象字段；重复输入会去重。非 JSON 请求体、Cookie、登录凭据和路径变量需自行核对补齐。密钥使用临时变量。
- 校验按实际 HTTP 状态码、状态码段、`default` 的顺序匹配响应，再匹配 `Content-Type`。支持 JSON、`+json` 和文本，检查类型、必填、数组元素、可空、枚举、数值边界和长度等。失败时查看字段路径、规则、预期和实际类型。遇到缺失契约、截断、无法解析、超出校验预算或未支持的约束时，不判定结构校验通过。
