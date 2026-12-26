# 请求体与附件上传

如果有本地 ZIP、大文件或需要反复测试的样本，先在工作台选文件并保存请求。之后可以直接告诉模型：

> 用 Apitty 查找“资料上传”分组里的“上传 ZIP”，按保存的请求 ID 执行，检查状态码和断言，给我历史编号。失败时先读响应，不要自动重发。

工作台和 MCP 需要使用同一个工作区。默认都使用当前用户的本地数据目录；自定义时为两个进程指定相同的 `APITTY_DATA_DIR`。

## 在工作台操作

1. 输入接口 URL，选择方法，打开「请求体」。
2. 按接口约定选择格式。接口直接接收 ZIP 字节时选「二进制文件」；接口要求 `multipart/form-data` 时选对应选项，填写普通字段，选择文件并检查**字段名**（如 `archive`）。文件名和表单字段名是两个不同的值。
3. 选中文件后会分片导入工作区。等进度结束，再点「发送」或「保存」。导入的接口若提示缺少附件，请补齐对应字段；同一个字段可以选择多个文件。
4. 在响应区查看状态码、耗时和断言。历史的请求详情保留文件名、大小、类型和附件 ID，可以重新发送。

| `body_type` | 参数与发送方式 |
| --- | --- |
| `none` | 不发送请求体。 |
| `text` | `body` 是纯文本。省略 `body_type` 时沿用此格式。 |
| `json` | `body` 是序列化后的 JSON 字符串，变量放在引号内，例如 `"{\"name\":\"{{name}}\"}"`。 |
| `xml` | `body` 是 XML 字符串。变量值会转义，不支持 DTD，嵌套最多 128 层。 |
| `form` | `body` 使用已编码的 `application/x-www-form-urlencoded` 字符串，如 `name=A%2BB&lang=zh`。 |
| `binary` | `files` 只放一个文件，按原始字节发送。默认用该文件的 `mime` 作为 `Content-Type`。 |
| `multipart` | `fields` 为普通字段的字符串映射，`files` 为附件数组，发送时至少提供一项。由程序生成边界和 `Content-Type`，请删除手写的 `Content-Type`。 |

## 通过 MCP 新建上传请求

以下 JSON 是各工具的 `arguments`。可先运行 `apitty serve 8090`，用本地 `/echo` 检查发送流程。该接口只回显请求，不做解压或业务校验。正式测试时请换成目标地址和对应断言。

**1. `upload_attachment`：** 这是一个 22 字节的空 ZIP，用于测试传输。

```json
{"data_base64":"UEsFBgAAAAAAAAAAAAAAAAAAAAAAAA=="}
```

返回 `id`、累计字节数 `size` 和 `complete`。只有 `complete: true` 的附件可以发送。下面的 `<附件ID>` 需替换为返回的 32 位小写十六进制 `id`，不要填磁盘路径。

**2. `save_request`：** 保存一个 multipart 请求。

```json
{
  "request": {
    "name": "上传 ZIP",
    "collection": "资料上传",
    "method": "POST",
    "url": "http://127.0.0.1:8090/echo",
    "body_type": "multipart",
    "fields": {"purpose": "example"},
    "files": [
      {"id": "<附件ID>", "field": "archive", "filename": "empty.zip", "mime": "application/zip"}
    ],
    "expect": {"status": 200, "json_equals": {"/method": "POST"}}
  }
}
```

每个附件必填 `id`、`filename`（仅文件名）。`field` 默认 `file`，`mime` 默认 `application/octet-stream`，`size` 由程序读取。`fields` 的值支持 `{{变量名}}`，文件名和文件内容不做变量替换。

**3. `send_request`：** 用保存结果中的数字 `id` 执行，如 `{"id":12}`。批量测试可调用 `run_batch`，例如 `{"ids":[12,15],"stop_on_failure":true}`，再用 `get_run` 按历史编号查看详情。请求 ID、附件 ID 和历史编号分别用于不同的操作。

也可以直接调用 `send_request`，按二进制发送同一个附件：

```json
{
  "request": {
    "method": "POST",
    "url": "http://127.0.0.1:8090/echo",
    "body_type": "binary",
    "files": [{"id": "<附件ID>", "filename": "empty.zip", "mime": "application/zip"}],
    "expect": {"status": 200}
  }
}
```

从外部接口集导入的模板可能有 `missing_files`，列出未补齐的文件字段。先调用 `get_request`，按字段名补上 `files`，从 `missing_files` 移除已补齐的条目，再用原请求 ID 调用 `save_request`。只要仍有缺失项，执行就会被阻止。工作台选取文件时自动匹配字段。

## 分片、限制和清理

- `upload_attachment` 每段最多 **512 KiB**（解码后）。先分割原始字节，再对每段单独做标准 Base64 编码。首段省略 `id`、设 `complete: false`；后续传同一 `id` 和上次返回的 `size` 作为 `offset`，仅末段设 `complete: true`。偏移不一致会拒绝追加。完成后不能改写。
- 每个请求附件合计最多 **64 MiB**，最多 8 个文件和 128 个普通表单字段。请求模板及变量展开后的 JSON 各限 256 KiB，内含文件元数据，文件正文单独存放。内置 `/echo` 的请求体上限为 12 MiB，大文件请用实际上传接口。
- 附件存放在工作区的 `attachments` 目录。请求和历史只引用文件；发送时流式读取。断言先检查响应，再将识别出的原文、JSON 转义或标准 Base64 文件回显替换成 `[redacted]`。局部回显或服务端转换过的内容可能无法识别。
- 「移除附件引用」只修改当前请求。「本次导入」可以复用本窗口导入的文件，或清理已从所有标签移除且未发送、未保存的文件。关闭窗口后此列表清空，文件仍留在工作区。删除请求或清空历史也不会删除附件。
- `delete_attachment` 接受 `{"id":"<附件ID>"}`，可永久删除完整文件或中断的上传。操作前先检查其他请求、窗口和 MCP 任务是否仍在使用；删除后引用该 ID 的请求需重新选择附件。
