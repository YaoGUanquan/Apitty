use crate::model::{Outcome, Request, UploadFile};
use anyhow::{Context, Result, anyhow, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use reqwest::blocking::{Body, RequestBuilder, multipart};
use serde::Deserialize;
use serde_json::{Value, json};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

const CHUNK: usize = 512 * 1024;
const FILE_LIMIT: u64 = 64 * 1024 * 1024;
const MAX_FILES: usize = 8;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Chunk {
    id: Option<String>,
    #[serde(default)]
    offset: u64,
    data_base64: String,
    complete: Option<bool>,
}

fn check_id(id: &str) -> Result<()> {
    ensure!(
        id.len() == 32 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')),
        "附件 ID 无效，请使用 upload_attachment 返回的 id"
    );
    Ok(())
}

fn folder(data: &Path) -> Result<PathBuf> {
    let dir = data.join("attachments");
    ensure!(
        dir.symlink_metadata().is_ok_and(|meta| meta.is_dir()),
        "附件目录不可用，请重新上传"
    );
    Ok(dir)
}

// The UI and MCP may be separate processes. Serialize short append/delete operations
// so a stale offset can never append twice, or mutate a file after publication.
fn writer(data: &Path) -> Result<(PathBuf, File)> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.recursive(true).create(data.join("attachments"))?;
    let dir = folder(data)?;
    let guard = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(dir.join(".lock"))?;
    guard.lock().context("无法锁定附件目录")?;
    Ok((dir, guard))
}

pub fn upload_attachment(data: &Path, args: Value) -> Result<Value> {
    let chunk: Chunk = serde_json::from_value(args).map_err(|_| anyhow!("附件参数无效"))?;
    let complete = chunk.complete.unwrap_or(true);
    ensure!(
        chunk.data_base64.len() <= CHUNK.div_ceil(3) * 4,
        "单个附件分片不得超过 512 KiB"
    );
    let bytes = STANDARD
        .decode(chunk.data_base64)
        .map_err(|_| anyhow!("附件不是有效的标准 Base64"))?;
    ensure!(
        bytes.len() <= CHUNK && (!bytes.is_empty() || complete),
        "分片不能为空或超过 512 KiB"
    );
    let size = chunk
        .offset
        .checked_add(bytes.len() as u64)
        .filter(|&size| size <= FILE_LIMIT)
        .context("附件不得超过 64 MiB")?;
    let new = chunk.id.is_none();
    let id = match chunk.id {
        Some(id) => {
            check_id(&id)?;
            id
        }
        None => {
            ensure!(chunk.offset == 0, "首个分片的偏移必须为 0");
            let mut random = [0; 16];
            getrandom::fill(&mut random).map_err(|_| anyhow!("无法生成附件 ID"))?;
            format!("{:032x}", u128::from_be_bytes(random))
        }
    };
    let (dir, _guard) = writer(data)?;
    let part = dir.join(format!("{id}.part"));
    let ready = dir.join(&id);
    ensure!(!ready.try_exists()?, "附件已完成，不可修改");
    if !new {
        ensure!(
            part.symlink_metadata().is_ok_and(|m| m.is_file()),
            "未找到未完成的附件"
        );
    }
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(new)
        .open(&part)
        .context("无法打开附件分片")?;
    ensure!(
        file.seek(SeekFrom::End(0))? == chunk.offset,
        "分片偏移不一致，未追加"
    );
    let append = (|| -> std::io::Result<()> {
        file.write_all(&bytes)?;
        if complete {
            file.sync_all()?;
        }
        drop(file);
        if complete {
            fs::rename(&part, ready)?;
        }
        Ok(())
    })();
    if let Err(error) = append {
        // Keep the previous offset reusable when the last append or rename fails.
        if new {
            fs::remove_file(part)?;
        } else {
            OpenOptions::new()
                .write(true)
                .open(part)?
                .set_len(chunk.offset)?;
        }
        return Err(error).context("附件写入失败，未完成上传");
    }
    Ok(json!({"id":id,"size":size,"complete":complete}))
}

pub fn delete_attachment(data: &Path, args: Value) -> Result<Value> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Delete {
        id: String,
    }
    let Delete { id } = serde_json::from_value(args).map_err(|_| anyhow!("请提供附件 ID"))?;
    check_id(&id)?;
    let (dir, _guard) = writer(data)?;
    let path = dir.join(&id);
    let path = if path.try_exists()? {
        path
    } else {
        dir.join(format!("{id}.part"))
    };
    ensure!(
        path.symlink_metadata().is_ok_and(|m| m.is_file()),
        "找不到附件"
    );
    fs::remove_file(path).context("无法删除附件")?;
    Ok(json!({"deleted":true}))
}

fn open(data: &Path, file: &UploadFile) -> Result<(File, u64)> {
    check_id(&file.id)?;
    let path = folder(data)?.join(&file.id);
    ensure!(
        path.symlink_metadata().is_ok_and(|m| m.is_file()),
        "附件不存在或上传未完成"
    );
    let reader = File::open(path).context("无法读取附件")?;
    let size = reader.metadata()?.len();
    ensure!(size <= FILE_LIMIT, "附件不得超过 64 MiB");
    Ok((reader, size))
}

pub fn resolve_files(data: &Path, request: &mut Request) -> Result<()> {
    ensure!(request.files.len() <= MAX_FILES, "每个请求最多 8 个附件");
    for file in &mut request.files {
        file.size = open(data, file)?.1;
    }
    Ok(())
}

fn validate_field(name: &str) -> Result<()> {
    ensure!(
        !name.trim().is_empty()
            && name.len() <= 256
            && !name.contains(['"', '\\'])
            && !name.contains(char::is_control),
        "multipart 字段名无效"
    );
    Ok(())
}

pub(super) fn validate(request: &Request, template: bool) -> Result<()> {
    let kind = request.body_type.as_str();
    ensure!(
        request.files.len() + request.missing_files.len() <= MAX_FILES,
        "每个请求最多 8 个附件"
    );
    for field in &request.missing_files {
        validate_field(field)?;
    }
    if !request.missing_files.is_empty() {
        ensure!(
            matches!(kind, "binary" | "multipart"),
            "仅文件请求体可标记待补充附件"
        );
        ensure!(
            template,
            "请先补充附件：{}",
            request.missing_files.join("、")
        );
    }
    match kind {
        "none" | "binary" | "multipart" => {
            ensure!(request.body.is_none(), "此请求体类型不接受文本 body")
        }
        "text" | "json" | "xml" | "form" => {}
        _ => bail!("请求体类型无效"),
    }
    if kind == "binary" {
        ensure!(
            request.files.len() + request.missing_files.len() == 1,
            "二进制请求请选择一个文件"
        );
    } else if kind == "multipart" {
        ensure!(
            template || !request.files.is_empty() || !request.fields.is_empty(),
            "请添加 multipart 字段或文件"
        );
        ensure!(
            !has_content_type(request),
            "multipart 会自动设置 Content-Type 和边界，请移除该请求头"
        );
    } else {
        ensure!(request.files.is_empty(), "仅 binary 和 multipart 支持附件");
    }
    ensure!(
        kind == "multipart" || request.fields.is_empty(),
        "仅 multipart 可填写 fields"
    );
    ensure!(request.fields.len() <= 128, "multipart 最多 128 个文本字段");
    for key in request.fields.keys() {
        validate_field(key)?;
    }
    let mut remaining = FILE_LIMIT;
    for file in &request.files {
        check_id(&file.id)?;
        validate_field(&file.field)?;
        let name = file.filename.trim();
        ensure!(
            !matches!(name, "" | "." | "..")
                && file.filename.len() <= 255
                && !file.filename.contains(['/', '\\', '"', ':'])
                && !file.filename.contains(char::is_control),
            "请使用文件名，不可包含路径或控制字符"
        );
        ensure!(
            file.mime.len() <= 256
                && !file.mime.contains(char::is_control)
                && file
                    .mime
                    .parse::<mime::Mime>()
                    .is_ok_and(|m| m.type_() != mime::STAR && m.subtype() != mime::STAR),
            "文件 MIME 无效"
        );
        remaining = remaining
            .checked_sub(file.size)
            .context("附件总大小不得超过 64 MiB")?;
    }
    Ok(())
}

fn has_content_type(request: &Request) -> bool {
    request
        .headers
        .keys()
        .any(|k| k.eq_ignore_ascii_case("content-type"))
}

fn stream(data: &Path, file: &UploadFile) -> Result<impl Read + Send + 'static> {
    let (reader, size) = open(data, file)?;
    ensure!(file.size == size, "附件大小发生变化，请重新上传");
    Ok(reader.take(size))
}

/// Echo endpoints often return the upload verbatim, JSON-escaped or in Base64.
/// A small prefix bounds the comparison even for large files. This cannot
/// recognize arbitrary transformations by the server.
pub(super) fn scrub_echo(data: &Path, request: &Request, outcome: &mut Outcome) {
    if outcome.body.is_empty() && outcome.headers.is_empty() {
        return;
    }
    for file in request.files.iter().filter(|file| file.size > 0) {
        // A multiple of three avoids Base64 padding inside longer files.
        let mut prefix = [0; 63];
        let bytes = &mut prefix[..file.size.min(63) as usize];
        if !stream(data, file).is_ok_and(|mut reader| reader.read_exact(bytes).is_ok()) {
            // The file might have been deleted while the request was in flight.
            for value in outcome.headers.values_mut().chain([&mut outcome.body]) {
                if !value.is_empty() {
                    *value = "[redacted]".into();
                }
            }
            return;
        }
        let bytes: &[u8] = bytes;
        let text = String::from_utf8_lossy(bytes);
        let text = if file.size > 63 {
            text.strip_suffix('\u{fffd}').unwrap_or(&text)
        } else {
            &text
        };
        let quoted = Value::from(text).to_string();
        let escaped = &quoted[1..quoted.len() - 1];
        let encoded = STANDARD.encode(bytes);
        let echoes = |value: &str| {
            if bytes.len() >= 8 {
                return value.contains(&encoded) || value.contains(text) || value.contains(escaped);
            }
            let has_value = |pattern: &str| {
                value
                    .match_indices(pattern)
                    .any(|(index, _)| !value[index + pattern.len()..].trim_start().starts_with(':'))
            };
            value == text
                || value == encoded
                || has_value(&quoted)
                || has_value(&format!("\"{encoded}\""))
        };
        // The HTTP layer joins repeated values with ", ". For very short
        // uploads match complete values to avoid masking unrelated headers.
        for value in outcome.headers.values_mut() {
            if echoes(value) || (bytes.len() < 8 && value.split(", ").any(echoes)) {
                *value = "[redacted]".into();
            }
        }
        if echoes(&outcome.body)
            || (bytes.len() < 8
                && (outcome.body.contains(&format!("\r\n\r\n{text}\r\n--"))
                    || outcome
                        .body
                        .contains(&format!("\\r\\n\\r\\n{escaped}\\r\\n--"))))
        {
            outcome.body = "[redacted]".into();
        }
    }
}

pub(super) fn content_type(request: &Request) -> Option<&str> {
    if request.body_type == "multipart" {
        return Some("multipart/form-data");
    }
    if let Some(file) = request.files.first() {
        return Some(&file.mime);
    }
    request.body.as_ref()?;
    Some(match request.body_type.as_str() {
        "json" => "application/json",
        "form" => "application/x-www-form-urlencoded",
        "xml" => "application/xml; charset=utf-8",
        _ => "text/plain; charset=utf-8",
    })
}

pub(super) fn attach(
    mut builder: RequestBuilder,
    data: &Path,
    request: &Request,
) -> Result<RequestBuilder> {
    if request.body_type == "multipart" {
        let mut form = multipart::Form::new().percent_encode_noop();
        for (key, value) in &request.fields {
            form = form.text(key.clone(), value.clone());
        }
        for file in &request.files {
            let part = multipart::Part::reader_with_length(stream(data, file)?, file.size)
                .file_name(file.filename.clone())
                .mime_str(&file.mime)?;
            form = form.part(file.field.clone(), part);
        }
        return Ok(builder.multipart(form));
    }
    if let Some(file) = request.files.first() {
        builder = builder.body(Body::sized(stream(data, file)?, file.size));
    } else if let Some(body) = &request.body {
        builder = builder.body(body.clone());
    }
    Ok(builder)
}
