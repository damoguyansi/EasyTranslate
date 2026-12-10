//! HTTP 客户端：连接池、压缩、超时；代理优先取环境变量，其次 macOS 系统代理。

use reqwest::Client;
use std::sync::OnceLock;
use std::time::Duration;

static CLIENT: OnceLock<Client> = OnceLock::new();

pub fn client() -> &'static Client {
    CLIENT.get_or_init(|| {
        let mut builder = Client::builder()
            .user_agent(et_core::translator::USER_AGENT)
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(15))
            .pool_idle_timeout(Duration::from_secs(90))
            .gzip(true)
            .brotli(true);
        if let Some(proxy) = proxy_from_env().or_else(system_proxy) {
            builder = builder.proxy(proxy);
        }
        builder.build().unwrap_or_else(|error| {
            tracing::warn!(%error, "HTTP 客户端初始化失败，使用默认配置");
            Client::new()
        })
    })
}

fn proxy_from_env() -> Option<reqwest::Proxy> {
    for key in [
        "HTTPS_PROXY",
        "https_proxy",
        "ALL_PROXY",
        "all_proxy",
        "HTTP_PROXY",
        "http_proxy",
    ] {
        if let Ok(value) = std::env::var(key) {
            let value = value.trim();
            if !value.is_empty() {
                if let Ok(proxy) = reqwest::Proxy::all(value) {
                    return Some(proxy);
                }
            }
        }
    }
    None
}

#[cfg(target_os = "macos")]
fn system_proxy() -> Option<reqwest::Proxy> {
    // 使用 system-configuration 依赖的 core-foundation 0.9，避免与其它版本的 CFType 混用
    use system_configuration::core_foundation::number::CFNumber;
    use system_configuration::core_foundation::string::CFString;
    use system_configuration::dynamic_store::SCDynamicStoreBuilder;

    let store = SCDynamicStoreBuilder::new("EasyTranslateProxy").build()?;
    let proxies = store.get_proxies()?;

    let string_value = |key: &str| -> String {
        let key = CFString::new(key);
        proxies
            .find(&key)
            .and_then(|value| value.downcast::<CFString>())
            .map(|value| value.to_string())
            .unwrap_or_default()
    };
    let number_value = |key: &str| -> i64 {
        let key = CFString::new(key);
        proxies
            .find(&key)
            .and_then(|value| value.downcast::<CFNumber>())
            .and_then(|value| value.to_i64())
            .unwrap_or(0)
    };
    let enabled = |key: &str| number_value(key) != 0;

    let (scheme, host, port) = if enabled("HTTPSEnable") {
        (
            "https",
            string_value("HTTPSProxy"),
            number_value("HTTPSPort"),
        )
    } else if enabled("HTTPEnable") {
        ("http", string_value("HTTPProxy"), number_value("HTTPPort"))
    } else if enabled("SOCKSEnable") {
        (
            "socks5h",
            string_value("SOCKSProxy"),
            number_value("SOCKSPort"),
        )
    } else {
        return None;
    };

    if host.is_empty() || port <= 0 {
        return None;
    }
    let url = format!("{scheme}://{host}:{port}");
    match reqwest::Proxy::all(&url) {
        Ok(proxy) => {
            tracing::info!(%url, "使用系统代理");
            Some(proxy)
        }
        Err(error) => {
            tracing::warn!(%error, %url, "系统代理配置无效");
            None
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn system_proxy() -> Option<reqwest::Proxy> {
    None
}
