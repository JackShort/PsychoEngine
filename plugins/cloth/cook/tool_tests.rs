use super::*;

fn run(method: &str, args: Value) -> (Value, Vec<Product>) {
    handle(method, &args, &Files::new()).unwrap()
}
fn read(list: &[Product], id: &str) -> Value {
    let payload = &list.iter().find(|p| p.id == id).unwrap().data;
    serde_json::from_slice(payload).unwrap()
}

#[test]
fn examples_execute() {
    let schema = describe().unwrap();
    for (method, tool) in schema["methods"].as_object().unwrap() {
        let _ = run(method, tool["example"].clone());
    }
}

#[test]
fn templates_match_installed_patterns() {
    for (preset, n, f) in [
        ("banner", 20, 24),
        ("sheet", 36, 50),
        ("sail", 54, 64),
        ("curtain", 32, 42),
        ("net", 36, 42),
        ("cape", 49, 72),
    ] {
        let (report, products) = run("create", json!({"preset":preset}));
        assert_eq!(report["counts"]["nodes"], n);
        assert_eq!(report["counts"]["triangles"], f);
        assert_eq!(report["layout"], "full");
        assert_eq!(report["probeAvailable"], true);
        let source = read(&products, "source");
        let records = read(&products, "records");
        assert_eq!(sha(&records).unwrap(), report["assetSha256"]);
        assert_eq!(
            read(&products, "probe")["case"]["entities"][0]["components"],
            records
        );
        let (second, derived) = run("compile", json!({"source":source}));
        assert_eq!(report, second);
        assert_eq!(read(&derived, "records"), records);
        if preset == "net" {
            assert_eq!(report["diagnostics"]["boundaryLoops"], 5);
        }
        if preset == "sail" {
            assert_eq!(records["Stitches"]["count"], 9);
            assert_eq!(records["Stitches"]["segment"][8], 8);
            assert_eq!(records["Stitches"]["seam"][0], stable("curved").unwrap());
        }
    }
}

#[test]
fn identity_channels_and_patch_replay() {
    let (a, products) = run(
        "create",
        json!({"preset":"sheet","shape":{"rows":2,"columns":2}}),
    );
    let src = read(&products, "source");
    let records = read(&products, "records");
    assert_eq!(a["layout"], "mini");
    assert_eq!(records["MiniSurface"]["rest"].as_array().unwrap().len(), 16);
    assert_eq!(
        records["MiniTextile"]["compliance"]
            .as_array()
            .unwrap()
            .len(),
        40
    );
    assert!(records["MiniRender"].get("mapB").is_none());
    let (b, edited) = run(
        "edit",
        json!({"source":src,"patch":{"material":{"density":0.43}},"expected":a["sourceSha256"]}),
    );
    assert_ne!(a["assetSha256"], b["assetSha256"]);
    assert_eq!(a["binding"], b["binding"]);
    assert!((b["massKg"].as_f64().unwrap() - 0.43).abs() < 1e-9);
    let (undo, _) = run(
        "edit",
        json!({"source":read(&edited,"source"),"patch":{"material":null}}),
    );
    assert_eq!(a, undo);
    let (c, _) = run("edit", json!({"source":src,"patch":{"attachments":[]}}));
    assert_eq!(a["topology"], c["topology"]);
    assert_ne!(a["binding"], c["binding"]);
}

#[test]
fn steady_loading() {
    let (a, _) = run(
        "load",
        json!({"source":{"schema":1,"preset":"sheet"},"wind":[0,0,8]}),
    );
    let z = a["load"]["forceN"][2].as_f64().unwrap();
    assert!((z - 0.6125 * 1.18 * 64.).abs() < 1e-8);
    assert!((a["load"]["torqueNm"][0].as_f64().unwrap() + z * 0.5).abs() < 1e-8);
    assert!(a["load"]["firstTick60HzN"][2].as_f64().unwrap() < z);
}

#[test]
fn malformed_input_fails_without_products() {
    for args in [
        json!({"preset":"bad"}),
        json!({"fabric":{"wind":[0,0,41]}}),
        json!({"solver":{"iterations":0}}),
        json!({"preset":"sheet","compact":"mini"}),
        json!({"preset":"cape","solver":{"selfContact":true}}),
        json!({"mesh":{"positions":[[0,0,0],[1,0,0],[0,1,0],[1,1,0]],"triangles":[[0,1,2],[1,2,3]]}}),
        json!({"attachments":[{"id":"a","group":"rail"},{"id":"b","group":"rail"}]}),
    ] {
        assert!(handle("create", &args, &Files::new()).is_err());
    }
}
