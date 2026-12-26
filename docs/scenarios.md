# 跨接口场景与权限回归

在工作台打开「提测与验收 → 场景与权限」。先保存测试环境、各个请求和对应断言，在场景中引用请求编号。加入计划后仍需保存计划版本。MCP 的 `scenario_preview` 只做预检；执行沿用 `qa_preview`、`qa_run`、`qa_report` 和 `qa_cancel`，无需额外脚本。

## 创建与查询一个样例

假设在独立的本机模拟服务中已保存以下模板，实际使用时将地址和编号替换为你的测试数据：

| 编号 | 请求 | 模板断言 |
| --- | --- | --- |
| 11 | `POST {{base}}/samples` | HTTP 201；返回 `{"data":{"id":42}}` |
| 12 | `GET {{base}}/samples/{{id}}` | HTTP 200 且 `/state` 等于 `ready` |
| 13 | `DELETE {{base}}/samples/{{id}}` | HTTP 204；仅在需要收尾时选择 |

在 `qa` 环境中将 `base` 配为 `http://127.0.0.1:8080`。以下是 `scenario_preview` 的参数，`case` 对象也可放入 `qa_save_plan.cases`：

```json
{
  "environment": "qa",
  "case": {
    "id": "sample-readback",
    "name": "创建后查询样例",
    "kind": "scenario",
    "origin": "http://127.0.0.1:8080",
    "steps": [
      {"id":"create","phase":"setup","request_id":11},
      {"id":"read","request_id":12,"bindings":[
        {"from":"create","pointer":"/data/id","type":"integer","target":"path","key":"id"}
      ]},
      {"id":"close","phase":"cleanup","request_id":13,"bindings":[
        {"from":"create","pointer":"/data/id","type":"integer","target":"path","key":"id"}
      ]}
    ]
  }
}
```

- `steps` 按顺序执行，1–20 步。`depends_on` 引用排在前面的步骤 ID，绑定会自动添加依赖；独立步骤不依赖前一步。`phase` 默认 `step`。所有步骤和环境必须通过预检，并满足 `APITTY_ALLOWED_ORIGINS`（如有）。测试源为固定的协议、主机和端口，不含路径。写操作需在执行时显式允许，预览会列出写入和收尾步骤。
- 只从本次已通过且响应完整的步骤取值。`pointer` 为 JSON Pointer，支持最长 1024 字节的 `string`、`integer`、`number`、`boolean`。`path` 的 `key` 对应独占一个路径段的 `{{变量}}`，`query` 为查询参数名；两者分别编码。`body` 的 `key` 为已有 JSON 字段路径，如 `/order/id`，替换后保留原始类型。每步最多 16 个绑定，整个场景的绑定说明合计最多 12 KiB，展开请求合计最多 4 MiB。
- 前置失败、值缺失、类型不符或响应截断时，依赖步骤标为阻塞。每步记录运行编号、输入来源、HTTP 预期和结果、耗时、失败计数及前三个失败断言。原始动态值不写入共享环境、请求历史或报告。
- 收尾只能放在末尾，引用一次本轮前置 POST 返回 201 的 `/id` 或 `/data/id`。删除路径必须是同一创建路径加这个短 ID，且不能携带查询、附件或请求体；每次创建最多收尾一次。取消后不再调度普通步骤，已发送的请求不会回滚，仍尝试明确选中的收尾并单独记录结果。新一轮复测可能再次创建样例，执行前请核对写入范围。

## 固定样例的权限回归

1. 在获授权的测试环境中保存固定 GET 样例。使用 HTTPS 或本机回环 HTTP。模板须无请求体、附件和身份头，只接受 `Accept` 头；执行时只请求 JSON，不跟随重定向。URL 与查询只使用非敏感的隔离样例标识。
2. 在「权限回归」中按身份、资源、操作逐行登记。`public` 是明确的公开身份，其余角色只填本地凭据引用后缀，例如 `QA_A` 对应启动工作台或 MCP 的进程环境变量 `APITTY_TEST_ROLE_QA_A`。值由本机提供，按 Bearer 发送。不要在界面、用例或聊天中填写实际密钥。相同身份与请求的多项检查合并在一行。
3. 每行填写预期允许或拒绝、HTTP 状态、业务路径及 JSON 标量预期值。可见字段列出所有允许显示的叶子路径，包括业务路径，例如 `/code, /items/*/name`；`*` 表示数组成员，空数组或空对象按自身路径判断。禁用字段按路径判断，内部错误字段按任意层的非空值键名判断；需要的响应头必须存在且非空。
4. 选择「核对固定范围」，核对展开后的 GET 地址与角色、隔离样例，再勾选授权并保存。登记会替换当前环境的整个矩阵。工作台可撤销授权。MCP 只能用 `scenario_catalog` 查看可选规则别名，不能变更授权或读取凭据。模板目标变化后须重新核对。
5. 为计划选择规则，例如 `{"id":"sample-access","name":"样例读取权限","kind":"security","rules":["visitor","member"]}`。用 `qa_preview` 和 `qa_run` 时均需显式提供 `security: true`。缺少身份、未登记或不在批准范围时阻塞；不切换为默认角色。每个权限用例串行执行，最多 20 个请求、每秒 2 个、30 秒预算，单次请求最多 5 秒。可在执行记录中停止后续请求。

预期拒绝且业务内容符合规则时按通过记录。`policy_mismatch` 表示规则不符，`environment_error` 表示服务异常，`insufficient_evidence` 表示响应截断或超过字段检查上限，`manual_review` 表示需人工判断。报告仅保留脱敏结论和修复建议。用原计划及 `scope: "failed"`、`baseline` 报告编号和新的 `execution` 复测，前后结果分开保存。结论只适用于已验证的固定样例和规则。
