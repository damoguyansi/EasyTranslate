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
                    return Some(proxy.no_proxy(reqwest::NoProxy::from_env()));
                }
            }
        }
    }
    None
}

#[cfg(target_os = "macos")]
fn system_proxy() -> Option<reqwest::Proxy> {
    // 使用 system-configuration 依赖的 core-foundation 0.9，避免与其它版本的 CFType 混用
    use system_configuration::core_foundation::array::CFArray;
    use system_configuration::core_foundation::base::{CFType, TCFType};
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

    // 「HTTPS 代理」指承载 HTTPS 流量的代理，本身是明文 HTTP CONNECT，协议仍是 http://
    let (scheme, host, port) = if enabled("HTTPSEnable") {
        (
            "http",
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
    // 系统设置里的「忽略这些主机与域的代理设置」；`*.local` 转成 NoProxy 认识的 `.local`
    let exceptions: Vec<String> = proxies
        .find(&CFString::new("ExceptionsList"))
        .and_then(|value| value.downcast::<CFArray>())
        .map(|list| {
            list.get_all_values()
                .into_iter()
                .filter(|item| !item.is_null())
                .filter_map(|item| {
                    // SAFETY: 数组元素是系统返回的非空 CF 对象，get 规则会 retain 一次
                    unsafe { CFType::wrap_under_get_rule(item) }.downcast::<CFString>()
                })
                .map(|item| {
                    let item = item.to_string();
                    item.strip_prefix('*').map(str::to_string).unwrap_or(item)
                })
                .collect()
        })
        .unwrap_or_default();
    let url = format!("{scheme}://{host}:{port}");
    match reqwest::Proxy::all(&url) {
        Ok(proxy) => {
            tracing::info!(%url, ?exceptions, "使用系统代理");
            Some(proxy.no_proxy(reqwest::NoProxy::from_string(&exceptions.join(","))))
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
