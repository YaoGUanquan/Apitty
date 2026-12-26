use super::*;
use quick_xml::{
    Reader,
    events::{BytesStart, Event},
};
use std::collections::BTreeMap;

// Parse only supplied coverage evidence; never open paths from reports or execute project code.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Input {
    report: String,
    min_coverage: Option<f64>,
    file_filter: Option<String>,
    name: Option<String>,
    run_id: Option<i64>,
}

type Files = BTreeMap<String, BTreeMap<u32, bool>>;

pub(super) fn check(store: &Store, input: Input) -> Result<Value> {
    analyze(store, input, false)
}

pub(super) fn check_private(store: &Store, report: String) -> Result<Value> {
    let input = Input {
        report,
        min_coverage: None,
        file_filter: None,
        name: None,
        run_id: None,
    };
    analyze(store, input, true)
}

fn analyze(store: &Store, input: Input, redact: bool) -> Result<Value> {
    let title = input.name.as_deref().unwrap_or("代码覆盖率");
    ensure!(title.chars().count() <= 100, "名称过长");
    if let Some(id) = input.run_id {
        store.get_run(id)?;
    }
    let threshold = input
        .min_coverage
        .unwrap_or(store.setting::<Settings>("tests")?.min_coverage);
    ensure!((0.0..=100.0).contains(&threshold), "阈值范围 0–100");
    let filter = input.file_filter.unwrap_or_default();
    ensure!(filter.len() <= 512, "筛选条件过长");
    let text = input.report.trim_start_matches('\u{feff}').trim();
    ensure!(text.len() <= 8 * 1024 * 1024, "覆盖率文件最大 8 MiB");
    let mut files = Files::new();
    let format = if text.starts_with('<') {
        xml(&mut files, text)?
    } else {
        lcov(&mut files, text)?;
        "LCOV"
    };
    let mut total = 0;
    let mut hit = 0;
    let mut results = Vec::new();
    for (path, lines) in files {
        if !path.contains(&filter) || lines.is_empty() {
            continue;
        }
        total += lines.len();
        let covered = lines.values().filter(|&&executed| executed).count();
        hit += covered;
        let missing: Vec<_> = lines
            .iter()
            .filter_map(|(line, &ok)| (!ok).then_some(line))
            .take(100)
            .collect();
        let path = if redact {
            format!("file-{}", results.len() + 1)
        } else {
            path
        };
        results.push(
            json!({"path":path,"total":lines.len(),"hit":covered,"missing":missing,
            "truncated":missing.len()+covered<lines.len()}),
        );
    }
    ensure!(total > 0, "没有匹配的行覆盖率数据，请检查文件和筛选条件");
    let pct = hit as f64 * 100.0 / total as f64;
    store.report("coverage",title,json!({"format":format,"run_id":input.run_id,"file_filter":filter,
        "hit":hit,"total":total,"min_coverage":threshold,"coverage":pct,"passed":pct>=threshold,"files":results}))
}

fn record(files: &mut Files, path: &str, line: u32, hit: bool) -> Result<()> {
    ensure!(
        !path.is_empty() && path.len() <= 1024 && line > 0,
        "源文件名或行号无效"
    );
    if let Some(lines) = files.get_mut(path) {
        *lines.entry(line).or_default() |= hit;
    } else {
        ensure!(files.len() < 2000, "最多分析 2000 个源文件");
        files.insert(path.into(), BTreeMap::from([(line, hit)]));
    }
    Ok(())
}

fn lcov(files: &mut Files, text: &str) -> Result<()> {
    let mut path = None;
    for row in text.lines().map(str::trim) {
        if let Some(source) = row.strip_prefix("SF:") {
            ensure!(path.is_none(), "LCOV 记录未结束");
            path = Some(source);
        } else if let Some(data) = row.strip_prefix("DA:") {
            let mut columns = data.split(',');
            let line = columns.next().context("缺少行号")?.parse()?;
            let count = columns.next().context("缺少执行次数")?.parse::<u64>()?;
            record(files, path.context("LCOV 缺少 SF")?, line, count > 0)?;
        } else if row == "end_of_record" {
            path = None
        }
    }
    ensure!(path.is_none(), "LCOV 文件不完整，缺少 end_of_record");
    Ok(())
}

fn attr(e: &BytesStart<'_>, name: &str) -> Result<String> {
    Ok(e.try_get_attribute(name)?
        .context("覆盖率 XML 缺少必要属性")?
        .unescape_value()?
        .into_owned())
}

fn xml(files: &mut Files, text: &str) -> Result<&'static str> {
    let mut reader = Reader::from_str(text);
    reader.config_mut().expand_empty_elements = true;
    let mut package = String::new();
    let mut source = None;
    let mut format = None;
    let mut depth = 0usize;
    let mut method = false;
    loop {
        match reader.read_event()? {
            Event::Start(e) => {
                if depth == 0 {
                    ensure!(format.is_none(), "XML 包含多个根节点");
                    format = Some(match e.name().as_ref() {
                        b"report" => "JaCoCo",
                        b"coverage" => "Cobertura",
                        _ => bail!("仅支持 JaCoCo 和 Cobertura XML"),
                    });
                }
                depth += 1;
                ensure!(depth <= 64, "XML 层级过深");
                match (format, e.name().as_ref()) {
                    (Some("JaCoCo"), b"package") => package = attr(&e, "name")?,
                    (Some("JaCoCo"), b"sourcefile") => {
                        let file = attr(&e, "name")?;
                        source = Some(if package.is_empty() {
                            file
                        } else {
                            format!("{package}/{file}")
                        });
                    }
                    (Some("Cobertura"), b"class") => source = Some(attr(&e, "filename")?),
                    (Some("Cobertura"), b"method") => method = true,
                    (Some(kind), b"line") if !method => {
                        let path = source.as_deref().context("覆盖率行缺少所属文件")?;
                        let (line, hits) = if kind == "JaCoCo" {
                            ("nr", "ci")
                        } else {
                            ("number", "hits")
                        };
                        record(
                            files,
                            path,
                            attr(&e, line)?.parse()?,
                            attr(&e, hits)?.parse::<u64>()? > 0,
                        )?;
                    }
                    _ => {}
                }
            }
            Event::End(e) => {
                depth = depth.checked_sub(1).context("XML 节点未匹配")?;
                match e.name().as_ref() {
                    b"package" => package.clear(),
                    b"sourcefile" | b"class" => source = None,
                    b"method" => method = false,
                    _ => {}
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    ensure!(depth == 0, "覆盖率 XML 文件不完整");
    format.context("覆盖率 XML 为空")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn xml_and_lcov_use_unique_lines_and_count_unexecuted_code() {
        let dir = tempfile::tempdir().unwrap();
        let db = Store::open(&dir.path().join("work")).unwrap();
        for report in [
            "SF:api/a.rs\nDA:1,0\nDA:2,0\nend_of_record\nSF:api/a.rs\nDA:1,2\nend_of_record",
            r#"<report><package name="api"><sourcefile name="a.rs"><line nr="1" ci="4"/><line nr="2" ci="0"/></sourcefile></package></report>"#,
            r#"<coverage><class filename="api/a.rs"><method><line number="2" hits="1"/></method><lines><line number="1" hits="1"/><line number="2" hits="0"/></lines></class></coverage>"#,
        ] {
            let result = check(
                &db,
                parse(json!({"report":report,"min_coverage":51})).unwrap(),
            )
            .unwrap();
            assert_eq!(result["coverage"], 50.0);
            assert_eq!(result["passed"], false);
            assert_eq!(result["files"][0]["missing"], json!([2]));
            assert_eq!(
                db.get_report(result["report_id"].as_i64().unwrap())
                    .unwrap(),
                result
            );
        }
        for broken in [
            "DA:1,1",
            "SF:a\nDA:1,1",
            "<report>",
            "<report/>",
            "<coverage><class filename=\"a\"><line number=\"1\" hits=\"2\"/>",
        ] {
            assert!(check(&db, parse(json!({"report":broken})).unwrap()).is_err());
        }
    }
}
