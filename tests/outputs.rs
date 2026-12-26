//! Exercise separate authenticated workbench and MCP processes against one
//! isolated workspace. No external endpoints or user output directories.
#[path = "common/workspace.rs"]
mod workspace;
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
};
use workspace::{Web, mcp};

fn file(result: &Value, folder: &Path) -> PathBuf {
    let path = PathBuf::from(
        result["path"]
            .as_str()
            .unwrap_or_else(|| panic!("missing path: {result}")),
    );
    assert_eq!(path.parent(), Some(folder));
    assert_eq!(
        result["filename"],
        path.file_name().unwrap().to_str().unwrap()
    );
    assert!(path.is_file());
    assert!(result["warning"].is_null());
    path
}

#[test]
fn exports_survive_restart_and_history_eviction_without_leaking_private_paths() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let fallback = dir.join("测试 资料");
    let reports = dir.join("版本报告");
    let docs = dir.join("接口说明");
    let extra = dir.join("仅这一次");
    let web = Web::start(dir);
    let args = json!({"folders":{"default":fallback,"reports":reports,"docs":docs}});
    assert!(web.call("output_configure", args.clone())["error"].is_string());
    assert!(!fallback.exists());
    let state = web.call(
        "output_configure",
        json!({"folders":args["folders"],"create_missing":true}),
    );
    assert_eq!(state["effective"]["other"], json!(fallback));
    assert_eq!(state["effective"]["cases"], json!(fallback));
    let folders = web.call("output_browse", json!({"directory":dir}));
    assert!(
        folders["children"]
            .as_array()
            .unwrap()
            .contains(&json!(docs))
    );
    let req=web.call("save_request",json!({"request":{"name":"示例接口","method":"GET","url":"https://example.test/items","headers":{"Authorization":"Bearer {{token}}"}}}));
    let coverage = web.call(
        "check_coverage",
        json!({"report":"SF:C:\\private\\source.rs\nDA:1,1\nend_of_record\n"}),
    );
    drop(web);
    let web = Web::start(dir);
    assert_eq!(web.call("output_settings", json!({})), state);
    let request = json!({"request_id":req["id"]});
    let report = json!({"report_id":coverage["report_id"]});
    for args in [request.clone(), report.clone()] {
        let dest = if args["report_id"].is_number() {
            &reports
        } else {
            &docs
        };
        let first = file(&web.call("output_export", args.clone()), dest);
        let second = file(&mcp(dir, "output_export", args)["structuredContent"], dest);
        assert_ne!(first, second);
        let text = fs::read_to_string(first).unwrap();
        assert_eq!(text, fs::read_to_string(second).unwrap());
        assert!(!text.contains("private"));
        assert!(text.contains(if dest == &reports {
            "source.rs"
        } else {
            "示例接口"
        }));
    }
    let mut save = json!({"category":"other","stem":"交换 数据","ext":"json","content":"{\"token\":\"do-not-export\",\"count\":2}"});
    let exported = file(&web.call("output_save_as", save.clone()), &fallback);
    assert!(
        !fs::read_to_string(&exported)
            .unwrap()
            .contains("do-not-export")
    );
    save["directory"] = json!(extra);
    save["create_missing"] = json!(true);
    let once = file(&web.call("output_save_as", save), &extra);
    assert_eq!(web.call("output_settings", json!({})), state);
    fs::remove_file(once).unwrap();
    web.call("clear_history", json!({}));
    let records = web.call("output_history", json!({}));
    assert_eq!(records["items"].as_array().unwrap().len(), 6);
    assert_eq!(records["items"][0]["exists"], false);
    assert_eq!(records["items"][1]["exists"], true);
    web.call("output_configure", json!({"folders":{}}));
    file(&web.call("output_export", request), &dir.join("exports"));
    assert!(exported.is_file());
}

#[test]
fn models_cannot_change_or_browse_paths_and_invalid_folders_never_redirect() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let web = Web::start(dir);
    let args = json!({"category":"cases","stem":"test","ext":"json","content":"{}"});
    for (name, input) in [
        ("output_configure", json!({"folders":{"default":dir}})),
        ("output_browse", json!({"directory":dir})),
        ("output_history", json!({})),
        ("output_save_as", args.clone()),
        ("output_export", json!({"report_id":1,"directory":dir})),
    ] {
        assert_eq!(mcp(dir, name, input)["isError"], true, "{name}");
    }
    for stem in [
        "../escape",
        "..\\escape",
        "C:\\outside",
        "a:b",
        "NUL",
        "CoM1.txt",
        ".hidden",
    ] {
        let mut bad = args.clone();
        bad["stem"] = json!(stem);
        assert!(
            web.call("output_save_as", bad)["error"].is_string(),
            "{stem}"
        );
    }
    let target = dir.join("temporary");
    let state = web.call(
        "output_configure",
        json!({"folders":{"cases":target},"create_missing":true}),
    );
    assert_eq!(state["effective"]["cases"], json!(target));
    let mut stale = args.clone();
    stale["expected_directory"] = json!(dir.join("exports"));
    assert!(
        web.call("output_save_as", stale)["error"]
            .as_str()
            .unwrap()
            .contains("保存位置已更改")
    );
    fs::remove_dir(&target).unwrap();
    assert!(web.call("output_save_as", args.clone())["error"].is_string());
    assert!(!target.exists());
    fs::write(&target, b"unchanged").unwrap();
    assert!(web.call("output_save_as", args.clone())["error"].is_string());
    assert_eq!(fs::read(&target).unwrap(), b"unchanged");
    #[cfg(unix)]
    {
        fs::remove_file(&target).unwrap();
        std::os::unix::fs::symlink(dir, &target).unwrap();
        assert!(web.call("output_save_as", args.clone())["error"].is_string());
        assert!(!dir.join("test.json").exists());
        fs::remove_file(&target).unwrap();
        fs::create_dir(&target).unwrap();
        let original = target.metadata().unwrap().permissions();
        let mut readonly = original.clone();
        readonly.set_readonly(true);
        fs::set_permissions(&target, readonly).unwrap();
        let failed = web.call("output_save_as", args);
        fs::set_permissions(&target, original).unwrap();
        assert!(failed["error"].is_string());
    }
    assert_eq!(web.call("output_history", json!({}))["items"], json!([]));
    assert!(!dir.join("exports/test.json").exists());
}

#[test]
fn downloads_and_model_exports_honor_local_masking_rules() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let web = Web::start(dir);
    let configured = web.call(
        "qa_retention",
        json!({"policy":{"mask":["customerRef"]},"save":true}),
    );
    assert_eq!(configured["policy"]["mask"], json!(["customerRef"]));
    let args = json!({"category":"reports","stem":"sample","ext":"json","content":json!({
        "url":"https://example.test/path","items":[{"customerRef":"private-marker"}],
        "headers":[{"name":"Authorization","value":"private-marker"}],
        "embedded":"{\"customerRef\":\"private-marker\"}","evidence":"D:/private-marker/receipt"
    }).to_string()});
    let data = web.call("output_download", args);
    let text = data["content"].as_str().unwrap();
    assert!(!text.contains("private-marker"));
    assert!(text.contains("https://example.test/path"));
    let saved=web.call("save_request",json!({"request":{"name":"Sensitive","method":"GET","url":"https://example.test/items","query":{"customerRef":"private-marker"}}}));
    assert!(saved["id"].is_number());
    let denied = mcp(dir, "output_export", json!({"request_id":saved["id"]}));
    assert_eq!(denied["isError"], true);
    assert!(!denied.to_string().contains("private-marker"));
    assert!(!dir.join("exports").exists());
}

#[test]
fn concurrent_publication_never_overwrites_or_loses_an_entry() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let web = Web::start(dir);
    let docs = dir.join("exports");
    let paths = std::thread::scope(|scope| {
        let jobs: Vec<_> = (0..4)
            .map(|i| {
                let web = &web;
                let docs = &docs;
                scope.spawn(move || {
                    let content = format!("# 记录 {i}");
                    let args =
                        json!({"category":"docs","stem":"说明","ext":"md","content":content});
                    let path = file(&web.call("output_save_as", args), docs);
                    assert_eq!(fs::read_to_string(&path).unwrap(), content);
                    path
                })
            })
            .collect();
        jobs.into_iter()
            .map(|j| j.join().unwrap())
            .collect::<std::collections::BTreeSet<_>>()
    });
    assert_eq!(paths.len(), 4);
    assert_eq!(fs::read_dir(docs).unwrap().count(), 4);
    assert_eq!(
        web.call("output_history", json!({}))["items"]
            .as_array()
            .unwrap()
            .len(),
        4
    );
}
