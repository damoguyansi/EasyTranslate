//! 无界面自检：`easytranslate --selftest`
//!
//! 用于开发与 CI：验证 JSON/编码/TOTP 等纯逻辑，以及（默认）真实的翻译/词典请求。
//! 只依赖 et-core 与 HTTP 客户端，不启动任何窗口。

use serde_json::Value;

fn check(name: &str, ok: bool, detail: impl std::fmt::Display) -> bool {
    println!("{} {} — {}", if ok { "PASS" } else { "FAIL" }, name, detail);
    ok
}

async fn live_translate() -> (bool, String) {
    let request = match et_core::translator::prepare("hello world", "", "zh-Hans") {
        Ok(Some(request)) => request,
        Ok(None) => return (false, "请求准备失败".to_string()),
        Err(error) => return (false, error.message),
    };
    let url = et_core::translator::build_url(&request.from, &request.to);
    let body = et_core::translator::build_body(&request.text);
    let response = match crate::net::client()
        .post(url)
        .header("Content-Type", "application/json; charset=UTF-8")
        .body(body)
        .send()
        .await
    {
        Ok(response) => response,
        Err(error) => return (false, format!("网络错误：{error}")),
    };
    if !response.status().is_success() {
        return (false, format!("HTTP {}", response.status()));
    }
    match response.json::<Value>().await {
        Ok(data) => {
            let parsed = et_core::translator::parse_response(&data, "");
            (
                !parsed.text.is_empty(),
                format!("{:?} ← {}", parsed.text, parsed.detected),
            )
        }
        Err(error) => (false, format!("响应解析失败：{error}")),
    }
}

async fn live_dictionary() -> (bool, String) {
    let query = "significant";
    let url = format!(
        "{}?q={}&jsonversion=2&client=mobile",
        et_core::dictionary::ENDPOINT,
        et_core::codec::url_encode(query)
    );
    let response = match crate::net::client()
        .get(&url)
        .timeout(std::time::Duration::from_secs(8))
        .send()
        .await
    {
        Ok(response) => response,
        Err(_) => {
            // 网络抖动重试一次
            match crate::net::client()
                .get(&url)
                .timeout(std::time::Duration::from_secs(10))
                .send()
                .await
            {
                Ok(response) => response,
                Err(error) => return (false, format!("网络错误：{error}")),
            }
        }
    };
    if !response.status().is_success() {
        return (false, format!("HTTP {}", response.status()));
    }
    match response.json::<Value>().await {
        Ok(data) => match et_core::dictionary::parse_youdao(&data, query) {
            Some(entry) => (
                !entry.defs.is_empty(),
                format!(
                    "{} 条释义 / {} 音标",
                    entry.defs.len(),
                    entry.phonetics.len()
                ),
            ),
            None => (false, "未解析到词条".to_string()),
        },
        Err(error) => (false, format!("响应解析失败：{error}")),
    }
}

fn capture_test() -> bool {
    let Some(display) = et_macos::screen::display_at(0.0, 0.0) else {
        println!("FAIL capture — 没有可用显示器");
        return false;
    };
    let started = std::time::Instant::now();
    let frame = match et_macos::screen::capture_display(display) {
        Ok(frame) => frame,
        Err(error) => {
            println!("FAIL capture — {error}");
            return false;
        }
    };
    let capture_ms = started.elapsed().as_millis();
    println!(
        "INFO capture backend — {} ms / {}×{}",
        capture_ms, frame.width, frame.height
    );
    let width = (frame.width as f64 / frame.scale).min(640.0);
    let height = (frame.height as f64 / frame.scale).min(400.0);
    let selection = et_macos::annotate::Selection {
        x: 40.0,
        y: 40.0,
        w: width,
        h: height,
    };
    let composed = match et_macos::annotate::compose(
        &frame,
        selection,
        frame.scale,
        &[et_macos::annotate::Shape::Rect {
            x: 20.0,
            y: 20.0,
            w: 120.0,
            h: 60.0,
            color: "#ff3b30".into(),
            size: 3.0,
        }],
    ) {
        Ok(value) => value,
        Err(error) => {
            println!("FAIL annotate — {error}");
            return false;
        }
    };
    match et_macos::screen::encode_png(&composed.rgba, composed.width, composed.height) {
        Ok(png) => {
            let path = std::env::temp_dir().join("easytranslate-capture-test.png");
            let ok = std::fs::write(&path, &png).is_ok();
            println!(
                "{} capture — {}x{} 帧 / 选区 {}x{} / {} 字节 → {}",
                if ok { "PASS" } else { "FAIL" },
                frame.width,
                frame.height,
                composed.width,
                composed.height,
                png.len(),
                path.display()
            );
            ok
        }
        Err(error) => {
            println!("FAIL capture — {error}");
            false
        }
    }
}

pub fn run_blocking() -> ! {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("无法创建 tokio 运行时");

    let mut ok = true;
    ok &= check(
        "json",
        et_core::json::format_json(r#"{"b":1,"a":2}"#, "2", true)
            .map(|out| out.text.contains("\"a\": 2"))
            .unwrap_or(false),
        "格式化 + 排序",
    );
    ok &= check(
        "codec",
        et_core::codec::base64_decode(&et_core::codec::base64_encode("中文 🚀", false))
            .map(|v| v == "中文 🚀")
            .unwrap_or(false),
        "Base64 往返",
    );
    ok &= check(
        "totp",
        et_core::totp::create_manual_account(et_core::totp::AccountInput {
            issuer: "A".into(),
            secret: "JBSWY3DPEHPK3PXP".into(),
            ..Default::default()
        })
        .and_then(|account| et_core::totp::generate_totp(&account, 59_000))
        .map(|code| code.len() == 6)
        .unwrap_or(false),
        "TOTP 生成",
    );

    let json5 =
        et_core::json::parse_as("{ a: 'b', list: [1, 2,], }", et_core::json::JsonMode::Json5);
    ok &= check(
        "json-modes",
        json5.map(|value| value["a"] == "b").unwrap_or(false),
        "JSON5 解析",
    );
    ok &= check(
        "json-query",
        et_core::json::run_query(
            &serde_json::json!({ "items": [{ "id": 1 }, { "id": 2 }] }),
            et_core::json::QueryLang::Jsonpath,
            "$.items[*].id",
        )
        .map(|outcome| outcome.count == 2)
        .unwrap_or(false),
        "JSONPath 查询",
    );
    ok &= check("scroll-tap", scroll_tap_test(), "滚动事件监听");
    ok &= check("ocr", capture_test_ocr(), "Vision OCR 识别");
    ok &= check("window-shadow", capture_test_shadow(), "窗口阴影渲染");
    ok &= check(
        "json-jq",
        et_core::json::run_query(
            &serde_json::json!({ "items": [{ "id": 1 }, { "id": 2 }] }),
            et_core::json::QueryLang::Jq,
            ".items[].id",
        )
        .map(|outcome| outcome.count == 2)
        .unwrap_or(false),
        "jq 查询",
    );
    ok &= check(
        "json-schema",
        {
            let document = serde_json::json!({ "a": 1, "list": [1, 2] });
            let schema = et_core::json::infer_schema(&document);
            et_core::json::validate_schema(&schema, &document)
                .map(|issues| issues.is_empty())
                .unwrap_or(false)
        },
        "Schema 推断 + 校验",
    );
    ok &= check(
        "json-diff",
        et_core::json::diff(
            &serde_json::json!({ "a": 1 }),
            &serde_json::json!({ "a": 2 }),
        )
        .len()
            == 1,
        "结构对比",
    );
    ok &= check(
        "json-convert",
        et_core::json::convert::convert(
            r#"{"name":"et"}"#,
            et_core::json::DataFormat::Json,
            et_core::json::DataFormat::Yaml,
        )
        .map(|text| text.contains("name: et"))
        .unwrap_or(false),
        "JSON → YAML",
    );
    ok &= check(
        "json-xml",
        et_core::json::convert::convert(
            r#"{"name":"et","list":[1,2]}"#,
            et_core::json::DataFormat::Json,
            et_core::json::DataFormat::Xml,
        )
        .map(|text| text.contains("<name>et</name>"))
        .unwrap_or(false),
        "JSON → XML",
    );
    ok &= check(
        "json-repair",
        et_core::json::repair("{ a: 'b', }")
            .map(|outcome| outcome.value["a"] == "b")
            .unwrap_or(false),
        "宽松 JSON 修复",
    );

    // 权限状态（只读，不触发系统弹窗）与 AX 读取路径冒烟
    let screen = et_macos::permissions::screen_status();
    let accessibility = et_macos::permissions::accessibility_trusted();
    let selection = et_macos::selection::read_selected_text();
    println!(
        "INFO permissions — screen={screen} accessibility={accessibility} selection={}",
        selection
            .as_deref()
            .map(|t| format!("{} 字", t.chars().count()))
            .unwrap_or_else(|| "无".to_string())
    );

    ok &= capture_test();

    let (network_ok, detail) = runtime.block_on(live_translate());
    ok &= check("translate", network_ok, detail);
    let (dict_ok, detail) = runtime.block_on(live_dictionary());
    ok &= check("dictionary", dict_ok, detail);

    println!("{}", if ok { "SELFTEST OK" } else { "SELFTEST FAILED" });
    std::process::exit(if ok { 0 } else { 1 });
}

fn capture_test_ocr() -> bool {
    match et_macos::screen::active_displays().into_iter().next() {
        Some(display) => {
            let Ok(frame) = et_macos::screen::capture_display(display) else {
                return false;
            };
            let selection = et_macos::annotate::Selection {
                x: 0.0,
                y: 0.0,
                w: 900.0,
                h: 240.0,
            };
            let Ok(composed) = et_macos::annotate::compose(&frame, selection, display.scale, &[])
            else {
                return false;
            };
            let Ok(png) =
                et_macos::screen::encode_png(&composed.rgba, composed.width, composed.height)
            else {
                return false;
            };
            match et_macos::ocr::recognize_text(&png, &["zh-Hans", "en-US"]) {
                Ok(text) => {
                    let lines = text.lines().filter(|line| !line.trim().is_empty()).count();
                    println!("INFO ocr — {lines} 行");
                    true
                }
                Err(error) => {
                    println!("INFO ocr — 失败：{error}");
                    false
                }
            }
        }
        None => false,
    }
}

fn capture_test_shadow() -> bool {
    match et_macos::screen::active_displays().into_iter().next() {
        Some(display) => {
            let Ok(frame) = et_macos::screen::capture_display(display) else {
                return false;
            };
            let selection = et_macos::annotate::Selection {
                x: 200.0,
                y: 200.0,
                w: 640.0,
                h: 400.0,
            };
            let Ok(composed) = et_macos::annotate::compose(&frame, selection, display.scale, &[])
            else {
                return false;
            };
            let (shadowed, pad) = et_macos::annotate::with_window_shadow(&composed, display.scale);
            if shadowed.width <= composed.width || shadowed.height <= composed.height || pad == 0 {
                return false;
            }
            let Ok(png) =
                et_macos::screen::encode_png(&shadowed.rgba, shadowed.width, shadowed.height)
            else {
                return false;
            };
            let path = std::env::temp_dir().join("easytranslate-shadow-test.png");
            if std::fs::write(&path, &png).is_err() {
                return false;
            }
            println!(
                "INFO shadow — {}×{} → {}×{} (pad {}px) / {} 字节 → {}",
                composed.width,
                composed.height,
                shadowed.width,
                shadowed.height,
                pad,
                png.len(),
                path.display()
            );
            true
        }
        None => false,
    }
}

fn scroll_tap_test() -> bool {
    let Ok(monitor) = et_macos::scroll_tap::ScrollMonitor::start() else {
        println!("INFO scroll-tap — 无法启动（权限不足）");
        return false;
    };
    for _ in 0..3 {
        et_macos::scroll::post_scroll_pixels(120);
        std::thread::sleep(std::time::Duration::from_millis(40));
    }
    std::thread::sleep(std::time::Duration::from_millis(200));
    let delta = monitor.take_delta();
    println!("INFO scroll-tap — delta={delta}");
    delta != 0
}
