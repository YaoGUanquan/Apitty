# 发布 Windows x64 稳定版

[Release Windows x64](../.github/workflows/release.yml) 在首次推送 `vX.Y.Z` 正式标签时自动发布。普通分支推送、预发布标签、删除或强制移动标签不会发布。版本号每段只允许十进制整数，不带前导零；例如 `v1.2.3`，不接受 `v01.2.3`、`v1.2.3-rc.1` 或 `v1.2.3+build`。

## 发布前

1. 将 `Cargo.toml` 中 `apitty` 的 `version` 更新为目标版本（不含 `v`），同步 `Cargo.lock`。核对差异，确保两者已提交到准备发布的同一提交，Windows、Linux 的常规 CI 均通过。
2. 核对目标提交、发布说明、远程仓库及已有 Releases。新版本须高于已发布的稳定版本，且不得已有同名标签、草稿或正式发布。限制 `v*` 标签创建权限，仅允许可信维护者发布。
3. 仓库需允许 GitHub Actions 的发布任务使用 `contents: write`。工作流使用内置 `GITHUB_TOKEN`，无需个人令牌。一次只推送一个版本，等待上一版发布完成。

以下 PowerShell 命令仅供维护者**决定正式发布后**执行。把 `v1.2.3` 换成实际版本，确保 `HEAD` 是已审核的提交。最后一行会触发公开发布。

```powershell
$tag = 'v1.2.3'
git status --short
git show -s --oneline HEAD
git tag -a $tag HEAD -m "Apitty $tag"
git push origin "refs/tags/$tag"
```

## 自动检查与发布

- Windows 只读构建任务用 `cargo metadata --locked` 核对清单、锁文件、标签与提交。通过格式、工作台脚本、Clippy 和 Rust 测试后，构建 `x86_64-pc-windows-msvc`，检查 `--version` 并计算 SHA-256。
- 发布任务从本次构建下载指定产物并重新计算 SHA-256。发布任务不检出仓库，也不运行下载的程序。它核对远端标签指向的提交和已有版本，再建立草稿，附带自动生成的发布说明、运行方式、构建提交及校验值。
- 草稿只上传 `apitty-windows-x86_64.exe`。工作流回读 GitHub Releases API，确认唯一资产的 ID、名称、大小、`state: uploaded` 及 `assets[].digest` 均符合预期。`digest` 必须为 `sha256:` 加上构建时的 64 位十六进制摘要。公开前再次核对标签、版本与草稿；全部满足后才将草稿发布为最新稳定版。

## 发布后核验

从对应版本的 GitHub Release 下载 `apitty-windows-x86_64.exe`，在下载目录执行以下命令。把 API 返回的 `digest` 与本地文件的 SHA-256 比较，确认 `draft` 和 `prerelease` 都为 `false`，再运行 `--version`。

```powershell
$tag = 'v1.2.3'
gh api "repos/YaoGUanquan/Apitty/releases/tags/$tag" --jq '{tag_name,draft,prerelease,assets:[.assets[]|{name,size,state,digest}]}'
(Get-FileHash -Algorithm SHA256 -LiteralPath .\apitty-windows-x86_64.exe).Hash.ToLowerInvariant()
.\apitty-windows-x86_64.exe --version
```

## 失败处理

- **构建失败**：未创建草稿。短暂的网络或运行器问题可在 Actions 中重跑。若需修改代码、清单或锁文件，使用新提交和新版本，不移动旧标签。
- **上传或校验失败**：工作流不会公开不完整的草稿，也不会覆盖、自动删除已有发布或资产。到 Releases 检查遗留草稿，确认原因并按仓库流程处理后再重跑。只要同名草稿存在，重跑就会停止。
- **发布请求超时或结果不明**：先通过 Releases 和上述 API 查明是否已公开。若已公开，检查标签与校验值，不重复发布。已发布的错误版本通过新版本修复。
