# 运行本地白盒测试

白盒测试运行你预先登记的项目测试，例如 `cargo test --locked`。工作台和 MCP 只能按名称选择配置，不能传入命令、目录、额外参数或报告路径。默认关闭。若只想分析已有覆盖率文件，可直接用 **自动化测试 → 覆盖率** 或 `check_coverage`，无需登记命令。

## 登记项目

1. 在你控制的本地目录新建 UTF-8 文件 `profiles.json`。将下面示例中的 `program` 和 `cwd` 改成实际绝对路径。Windows 可用 `(Get-Command cargo).Source` 查找 Cargo；`cwd` 指向包含 `Cargo.toml` 和 `Cargo.lock` 的受信项目。

```json
{
  "profiles": [
    {
      "name": "rust-unit",
      "program": "D:/tools/cargo/bin/cargo.exe",
      "args": ["test", "--locked"],
      "cwd": "D:/projects/orders",
      "timeout_ms": 120000
    }
  ]
}
```

2. 给启动 Apitty 的进程设置 `APITTY_TEST_PROFILES`，值为配置文件的本地绝对路径。下面是从项目根目录启动桌面的 PowerShell 示例：

```powershell
$env:APITTY_TEST_PROFILES = 'D:\local-config\profiles.json'
.\target\release\apitty.exe
```

3. 在 **自动化测试 → 白盒测试** 选择 `rust-unit`，点 **运行项目测试**。MCP 服务是独立进程，需要让客户端在启动 `apitty mcp` 时也传入相同环境变量。每个进程只在启动时读取一次配置，改动后需重启对应进程。删除环境变量并重启即可停用。

配置文件最多 64 KiB，可登记 1–32 项。名称必须唯一，限 1–64 个英文字母、数字、`-` 或 `_`。每项最多 64 个固定参数，每个参数最多 4096 字节。超时范围 100–600000 毫秒，默认 120000 毫秒。Windows 只接受 `.exe`。配置错误会停用该进程的白盒功能，不影响普通请求。

## 通过 MCP 测试

可以让模型执行：

> 列出 Apitty 已登记的测试。运行 `rust-unit`，给出整体结论、通过和失败数、报告编号；如果产生了覆盖率报告，也给出实际行覆盖率和阈值。

| 工具 | 参数 | 结果 |
| --- | --- | --- |
| `list_test_profiles` | `{}` | `configured`、`profiles`。各项只含 `name`、`timeout_ms`、`coverage` |
| `run_whitebox` | `{"profile":"rust-unit"}` | 同步等待结果，返回 `report_id`、`passed`、`status`、`elapsed_ms`、`exit_code`、`summary`、`coverage_status` 和 `coverage_report_id` |
| `get_report` | `{"id":27}` | 将 `27` 换成返回的测试报告或覆盖率报告编号 |

**以 `passed` 判断总体结果。** `status` 只表示测试进程的执行情况。`passed` / `failed` 分别表示测试成功或失败，`timed_out` 是超时，`start_error` 表示启动失败，`runner_error` 表示执行异常或输出超限。能识别 Rust 标准测试摘要时，`summary` 合计通过、失败、忽略数；执行了零项或存在失败项时不会判通过。其他格式的 `summary` 为 `null`，此时只根据进程退出状态和已启用的覆盖率要求判断，无法推断实际用例数。

## 可选：关联本次覆盖率

如果项目已配置 `cargo-llvm-cov`，可把示例中的 `args` 换为：

```json
["llvm-cov", "--lcov", "--output-path", "{coverage_file}"]
```

`{coverage_file}` 必须作为单独参数出现一次。Apitty 在 `cwd` 独占新建一个随机名称的空文件，将其绝对路径交给测试程序。程序应直接写入该文件，支持 LCOV、JaCoCo XML 或 Cobertura XML，最多 8 MiB。Apitty 只读本次创建的文件句柄，结束后清理临时文件。只写到标准输出、另存或替换文件都无法提供有效证据。

`coverage_status` 为 `collected` 时可用 `coverage_report_id` 查看结果，源文件名用 `file-1` 等编号代替。低于工作区的最低行覆盖率、缺少报告（`missing`）或报告无效（`invalid`）都会使总体结果失败，即使进程成功退出。未登记覆盖文件参数时为 `not_configured`，不要求覆盖率。

## 运行边界

测试程序和项目代码以当前系统用户身份执行，可能运行构建脚本、访问文件和网络。只登记自己信任的项目与程序。Apitty 直接启动程序，不调用 shell，不继承 MCP 的标准输入；仅传入系统路径、临时目录和常用工具链等基础环境变量。标准错误丢弃，标准输出限 1 MiB。原始日志、程序路径和参数不会写入测试报告。

同一配置文件一次只运行一项。首次执行会在旁边创建空的 `.lock` 文件，配置目录需要可写；进程释放锁后无需手工删除。Windows 使用 Job 对象回收子进程，Unix 在测试结束或超时时终止专属进程组。请使用前台测试命令，避免启动脱离该组的后台服务。
