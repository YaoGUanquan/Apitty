use super::*;

fn release(tag: &str) -> Release {
    serde_json::from_value(json!({
        "tag_name":tag, "draft":false,"prerelease":false,"body":"<b>notes</b>",
        "assets":[{
            "state":"uploaded","name":ASSET, "size":100,
            "digest":format!("sha256:{}", "ab".repeat(32)),
            "browser_download_url":format!("https://github.com/YaoGUanquan/Apitty/releases/download/{tag}/{ASSET}")
        }]
    })).unwrap()
}

#[test]
fn rejects_unchecked_stale_and_concurrent_installs_without_network_io() {
    let updater = Updater::new(true);
    let requested = json!({"version":"100.0.0"});
    assert!(updater.prepare(requested.clone()).is_err());
    assert!(updater.install(requested.clone()).is_err());
    let mut last = updater.last.lock().unwrap();
    *last = Some(evaluate(Some(release("v100.0.0")), true).unwrap());
    assert!(updater.install(requested).is_err());
    assert_eq!(updater.progress()["total"], 0);
    drop(last);
    assert!(updater.install(json!({"version":"100.0.0"})).is_err());
    assert!(updater.prepare(json!({"version":"1.0.0"})).is_err());
    assert!(updater.install(json!({"version":"1.0.0"})).is_err());
    assert!(
        updater
            .install(json!({"version":"100.0.0","path":"other"}))
            .is_err()
    );
    assert_eq!(updater.check(json!({})).unwrap()["latest"], "100.0.0");
    updater.discard(&json!("100.0.0"));
    assert!(updater.last.lock().unwrap().is_none());
}

#[test]
fn only_strictly_newer_stable_releases_are_offered() {
    let result = |r| evaluate(r, true).unwrap().result;
    assert_eq!(result(None)["status"], "empty");
    for tag in ["v0.0.0", &format!("v{CURRENT}")] {
        let current = result(Some(release(tag)));
        assert_eq!(current["status"], "current");
        assert_eq!(current["can_install"], false);
    }
    for tag in ["nightly", "v2.0.0-rc.1", "v2.0.0+build", "v01.0.0"] {
        assert!(evaluate(Some(release(tag)), true).is_err());
    }
    let mut r = release("v100.0.0");
    r.draft = true;
    assert!(evaluate(Some(r), true).is_err());
    let mut r = release("v100.0.0");
    r.prerelease = true;
    assert!(evaluate(Some(r), true).is_err());
    let browser = evaluate(Some(release("v100.0.0")), false).unwrap();
    assert_eq!(browser.result["status"], "available");
    assert!(browser.package.is_none());
    let desktop = result(Some(release("v100.0.0")));
    assert_eq!(desktop["notes"], "<b>notes</b>");
    assert_eq!(desktop["size"], 100);
    assert_eq!(
        desktop["can_install"],
        cfg!(all(windows, target_arch = "x86_64"))
    );
}

#[test]
fn missing_or_untrusted_assets_are_visible_but_not_installable() {
    for case in 0..7 {
        let mut r = release("v100.0.0");
        match case {
            0 => r.assets.clear(),
            1 => r.assets[0].size = MAX_SIZE + 1,
            2 => r.assets[0].digest = None,
            3 => r.assets[0].digest = Some(format!("sha256:{}", "x".repeat(64))),
            4 => r.assets[0].browser_download_url = "https://example.org/other.exe".into(),
            5 => r.assets[0].state = "new".into(),
            _ => r.assets.extend(release("v100.0.0").assets),
        }
        let check = evaluate(Some(r), true).unwrap();
        assert!(check.package.is_none());
        assert_eq!(check.result["status"], "available");
        assert_ne!(check.result["reason"], "");
    }
}
