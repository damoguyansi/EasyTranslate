//! 同步远端抽象：iCloud Drive（应用自管目录）、WebDAV、旧版本地文件夹。
//! 只负责字节读写与 ETag/条件写；加密与合并留在 sync.rs。

use serde_json::Value;
use std::path::{Path, PathBuf};

pub const ERR_CONFLICT: &str = "sync-conflict";
pub const WEBDAV_PASSWORD_ACCOUNT: &str = "sync-webdav-password";
pub const SYNC_FILE: &str = "auth.sync";
const WEBDAV_DIR: &str = "EasyTranslate";

/// 远端读取结果：文件字节 + ETag（无文件时为 None）。
pub type RemoteRead = Result<Option<(Vec<u8>, Option<String>)>, String>;

#[derive(Debug, Clone)]
pub struct RemoteEntry {
    pub name: String,
    pub bytes: Vec<u8>,
    pub etag: Option<String>,
}

pub fn is_conflict(error: &str) -> bool {
    error == ERR_CONFLICT
}

#[derive(Debug, Clone)]
pub enum RemoteKind {
    ICloud {
        path: PathBuf,
    },
    WebDav {
        url: String,
        username: String,
        password: String,
    },
    Folder {
        dir: PathBuf,
    },
}

fn now_millis() -> i128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i128)
        .unwrap_or(0)
}

fn home_dir() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_default())
}

pub fn icloud_root() -> PathBuf {
    home_dir().join("Library/Mobile Documents/com~apple~CloudDocs")
}

pub fn icloud_sync_path() -> PathBuf {
    icloud_root().join("EasyTranslate").join(SYNC_FILE)
}

pub fn icloud_available() -> bool {
    icloud_root().is_dir()
}

impl RemoteKind {
    pub fn from_config(config: &Value, webdav_password: Option<String>) -> Result<Self, String> {
        let kind = config.get("kind").and_then(Value::as_str).unwrap_or("");
        match kind {
            "icloud" => {
                let path = config
                    .get("icloud")
                    .and_then(|value| value.get("path"))
                    .and_then(Value::as_str)
                    .map(PathBuf::from)
                    .unwrap_or_else(icloud_sync_path);
                if !icloud_available() && path.starts_with(icloud_root()) {
                    return Err(
                        "iCloud Drive 未启用：系统设置 → Apple ID → iCloud → iCloud Drive"
                            .to_string(),
                    );
                }
                Ok(Self::ICloud { path })
            }
            "webdav" => {
                let webdav = config.get("webdav").cloned().unwrap_or(Value::Null);
                let url = webdav
                    .get("url")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let username = webdav
                    .get("username")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                if url.is_empty() {
                    return Err("请填写 WebDAV 地址".to_string());
                }
                if !(url.starts_with("https://")
                    || url.starts_with("http://127.0.0.1")
                    || url.starts_with("http://localhost"))
                {
                    return Err("WebDAV 必须使用 HTTPS（本地调试除外）".to_string());
                }
                let password =
                    webdav_password.ok_or_else(|| "请重新填写 WebDAV 密码".to_string())?;
                Ok(Self::WebDav {
                    url,
                    username,
                    password,
                })
            }
            _ => {
                let dir = config
                    .get("dir")
                    .and_then(Value::as_str)
                    .or_else(|| {
                        config
                            .get("folder")
                            .and_then(|v| v.get("dir"))
                            .and_then(Value::as_str)
                    })
                    .ok_or_else(|| "同步未配置".to_string())?;
                Ok(Self::Folder {
                    dir: PathBuf::from(dir),
                })
            }
        }
    }

    pub fn label(&self) -> String {
        match self {
            Self::ICloud { path } => format!("iCloud Drive · {}", path.display()),
            Self::WebDav { url, .. } => format!("WebDAV · {url}"),
            Self::Folder { dir } => format!("本地文件夹 · {}", dir.display()),
        }
    }

    pub fn read(&self) -> RemoteRead {
        match self {
            Self::ICloud { path } => icloud_read(path),
            Self::Folder { dir } => read_file(&dir.join(SYNC_FILE)),
            Self::WebDav {
                url,
                username,
                password,
            } => webdav_read(url, username, password),
        }
    }

    /// 读取主文件及 iCloud 冲突副本（如 `auth.sync 2`）。
    pub fn read_all(&self) -> Result<Vec<RemoteEntry>, String> {
        match self {
            Self::ICloud { path } => Ok(read_entries(path)),
            Self::Folder { dir } => Ok(read_entries(&dir.join(SYNC_FILE))),
            Self::WebDav { .. } => Ok(self
                .read()?
                .map(|(bytes, etag)| RemoteEntry {
                    name: SYNC_FILE.to_string(),
                    bytes,
                    etag,
                })
                .into_iter()
                .collect()),
        }
    }

    pub fn write(&self, data: &[u8], if_match: Option<&str>) -> Result<Option<String>, String> {
        match self {
            Self::ICloud { path } => icloud_write(path, data, if_match),
            Self::Folder { dir } => {
                std::fs::create_dir_all(dir).map_err(|e| format!("无法创建目录：{e}"))?;
                write_file(&dir.join(SYNC_FILE), data, if_match)
            }
            Self::WebDav {
                url,
                username,
                password,
            } => webdav_write(url, username, password, data, if_match),
        }
    }

    /// 把无法解密的旧版 auth.sync（含 iCloud 冲突副本）改名归档为 `.legacy-<时间戳>.bak`，
    /// 不删除任何字节；只有归档全部成功后才移除原文件名。
    pub fn archive_legacy(&self, stamp: i64) -> Result<Vec<String>, String> {
        let suffix = format!(".legacy-{stamp}.bak");
        match self {
            Self::ICloud { path } => {
                let parent = path
                    .parent()
                    .ok_or_else(|| "iCloud 同步路径无效".to_string())?;
                let entries = read_entries(path);
                let mut backups = Vec::new();
                for entry in entries {
                    let backup_name = format!("{}{}", entry.name.replace(' ', "-"), suffix);
                    let backup_path = parent.join(&backup_name);
                    icloud_write(&backup_path, &entry.bytes, None)?;
                    let original = parent.join(&entry.name);
                    std::fs::remove_file(&original).map_err(|error| {
                        format!(
                            "旧同步文件 {} 已备份，但删除原文件失败：{error}",
                            entry.name
                        )
                    })?;
                    backups.push(backup_name);
                }
                Ok(backups)
            }
            Self::Folder { dir } => {
                let main = dir.join(SYNC_FILE);
                let entries = read_entries(&main);
                let mut backups = Vec::new();
                for entry in entries {
                    let backup_name = format!("{}{}", entry.name.replace(' ', "-"), suffix);
                    let backup_path = dir.join(&backup_name);
                    std::fs::write(&backup_path, &entry.bytes)
                        .map_err(|error| format!("备份旧同步文件失败：{error}"))?;
                    std::fs::remove_file(dir.join(&entry.name)).map_err(|error| {
                        format!(
                            "旧同步文件 {} 已备份，但删除原文件失败：{error}",
                            entry.name
                        )
                    })?;
                    backups.push(backup_name);
                }
                Ok(backups)
            }
            Self::WebDav {
                url,
                username,
                password,
            } => {
                let Some((bytes, _)) = webdav_read(url, username, password)? else {
                    return Ok(Vec::new());
                };
                let backup_name = format!("{SYNC_FILE}{suffix}");
                webdav_put(url, username, password, &backup_name, &bytes, None, true)?;
                webdav_delete(url, username, password, SYNC_FILE)?;
                Ok(vec![backup_name])
            }
        }
    }

    pub fn test(&self) -> Result<String, String> {
        match self {
            Self::ICloud { path } => {
                let parent = path.parent().ok_or_else(|| "iCloud 路径无效".to_string())?;
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("无法写入 iCloud Drive：{e}"))?;
                let probe = parent.join(".et-probe");
                std::fs::write(&probe, b"easytranslate")
                    .map_err(|e| format!("iCloud 不可写：{e}"))?;
                let _ = std::fs::remove_file(&probe);
                Ok(format!("iCloud Drive 可用（读写正常）：{}", path.display()))
            }
            Self::Folder { dir } => {
                std::fs::create_dir_all(dir).map_err(|e| format!("无法创建目录：{e}"))?;
                Ok(format!("目录可用：{}", dir.display()))
            }
            Self::WebDav {
                url,
                username,
                password,
            } => {
                webdav_read(url, username, password)?;
                let probe = format!(".et-probe-{}", now_millis());
                webdav_put(
                    url,
                    username,
                    password,
                    &probe,
                    b"easytranslate",
                    None,
                    true,
                )
                .map_err(|error| format!("WebDAV 可读但不可写：{error}"))?;
                let cleanup = webdav_delete(url, username, password, &probe);
                match cleanup {
                    Ok(()) => Ok(format!("WebDAV 连接成功（读写正常）：{url}")),
                    Err(_) => Ok(format!("WebDAV 可写，但测试文件删除失败（可忽略）：{url}")),
                }
            }
        }
    }
}

fn read_entries(main: &Path) -> Vec<RemoteEntry> {
    let Some(parent) = main.parent() else {
        return Vec::new();
    };
    let mut entries = Vec::new();
    let Ok(list) = std::fs::read_dir(parent) else {
        return entries;
    };
    for item in list.flatten() {
        let name = item.file_name().to_string_lossy().to_string();
        let is_main = name == SYNC_FILE;
        let is_copy = name.starts_with("auth.sync ");
        if !(is_main || is_copy) || name.ends_with(".tmp") {
            continue;
        }
        if let Ok(Some((bytes, etag))) = read_file(&item.path()) {
            entries.push(RemoteEntry { name, bytes, etag });
        }
    }
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    entries
}

fn content_etag(bytes: &[u8]) -> String {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    bytes.hash(&mut hasher);
    format!("\"{:x}\"", hasher.finish())
}

fn icloud_read(path: &Path) -> RemoteRead {
    if path.starts_with(icloud_root()) {
        match std::fs::metadata(path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(format!("读取 iCloud 文件失败：{error}")),
            Ok(_) => {}
        }
        return match et_macos::icloud::coordinated_read(&path.display().to_string()) {
            Ok(bytes) => {
                let etag = Some(content_etag(&bytes));
                Ok(Some((bytes, etag)))
            }
            Err(_) => read_file(path),
        };
    }
    read_file(path)
}

fn icloud_write(
    path: &Path,
    data: &[u8],
    if_match: Option<&str>,
) -> Result<Option<String>, String> {
    if path.starts_with(icloud_root()) {
        if let Some(expected) = if_match {
            let current = icloud_read(path)?.and_then(|(_, etag)| etag);
            if current.as_deref() != Some(expected) {
                return Err(ERR_CONFLICT.to_string());
            }
        }
        et_macos::icloud::coordinated_write(&path.display().to_string(), data)?;
        return Ok(Some(content_etag(data)));
    }
    write_file(path, data, if_match)
}

fn read_file(path: &Path) -> RemoteRead {
    match std::fs::read(path) {
        Ok(bytes) => {
            let etag = std::fs::metadata(path)
                .ok()
                .and_then(|meta| meta.modified().ok())
                .map(|time| {
                    let millis = time
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_millis())
                        .unwrap_or(0);
                    format!("{millis}:{}", bytes.len())
                });
            Ok(Some((bytes, etag)))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("读取同步文件失败：{error}")),
    }
}

fn write_file(path: &Path, data: &[u8], if_match: Option<&str>) -> Result<Option<String>, String> {
    if let Some(expected) = if_match {
        let current = read_file(path)?.and_then(|(_, etag)| etag);
        if current.as_deref() != Some(expected) {
            return Err(ERR_CONFLICT.to_string());
        }
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("无法创建目录：{e}"))?;
    }
    let temp = path.with_extension("sync.tmp");
    std::fs::write(&temp, data).map_err(|e| format!("写入同步文件失败：{e}"))?;
    std::fs::rename(&temp, path).map_err(|e| format!("替换同步文件失败：{e}"))?;
    Ok(read_file(path)?.and_then(|(_, etag)| etag))
}

fn webdav_url(base: &str, username: &str, password: &str, suffix: &str) -> Result<String, String> {
    let _ = (username, password);
    let base = base.trim_end_matches('/');
    Ok(format!("{base}/{WEBDAV_DIR}/{suffix}"))
}

fn dav_client() -> Result<reqwest::blocking::Client, String> {
    reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .user_agent(concat!("EasyTranslate/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| format!("HTTP 客户端初始化失败：{e}"))
}

fn webdav_read(base: &str, username: &str, password: &str) -> RemoteRead {
    let url = webdav_url(base, username, password, SYNC_FILE)?;
    let response = dav_client()?
        .get(&url)
        .basic_auth(username, Some(password))
        .send()
        .map_err(|e| format!("WebDAV 连接失败：{e}"))?;
    match response.status().as_u16() {
        200..=299 => {
            let etag = response
                .headers()
                .get(reqwest::header::ETAG)
                .and_then(|value| value.to_str().ok())
                .filter(|value| !value.trim_start().starts_with("W/"))
                .map(str::to_string);
            let bytes = response.bytes().map_err(|e| e.to_string())?.to_vec();
            Ok(Some((bytes, etag)))
        }
        404 => Ok(None),
        401 | 403 => Err("WebDAV 认证失败，请检查账号/应用密码".to_string()),
        429 => Err("WebDAV 请求过于频繁，请稍后重试".to_string()),
        status => Err(format!("WebDAV 读取失败：HTTP {status}")),
    }
}

fn webdav_put(
    base: &str,
    username: &str,
    password: &str,
    file: &str,
    data: &[u8],
    if_match: Option<&str>,
    create_collection: bool,
) -> Result<Option<String>, String> {
    let url = webdav_url(base, username, password, file)?;
    let mut request = dav_client()?
        .put(&url)
        .basic_auth(username, Some(password))
        .header(reqwest::header::CONTENT_TYPE, "application/octet-stream")
        .body(data.to_vec());
    if let Some(etag) = if_match {
        request = request.header(reqwest::header::IF_MATCH, etag);
    }
    let response = request
        .send()
        .map_err(|e| format!("WebDAV 上传失败：{e}"))?;
    match response.status().as_u16() {
        200 | 201 | 204 => Ok(response
            .headers()
            .get(reqwest::header::ETAG)
            .and_then(|value| value.to_str().ok())
            .filter(|value| !value.trim_start().starts_with("W/"))
            .map(str::to_string)),
        409 if create_collection => {
            let collection = format!("{}/{WEBDAV_DIR}/", base.trim_end_matches('/'));
            let _ = dav_client()?
                .request(reqwest::Method::from_bytes(b"MKCOL").unwrap(), &collection)
                .basic_auth(username, Some(password))
                .send();
            webdav_put(base, username, password, file, data, if_match, false)
        }
        412 => Err(ERR_CONFLICT.to_string()),
        401 | 403 => Err("WebDAV 认证失败，请检查账号/应用密码".to_string()),
        429 => Err("WebDAV 请求过于频繁，请稍后重试".to_string()),
        status => Err(format!("WebDAV 上传失败：HTTP {status}")),
    }
}

fn webdav_write(
    base: &str,
    username: &str,
    password: &str,
    data: &[u8],
    if_match: Option<&str>,
) -> Result<Option<String>, String> {
    webdav_put(base, username, password, SYNC_FILE, data, if_match, true)
}

fn webdav_delete(base: &str, username: &str, password: &str, file: &str) -> Result<(), String> {
    let url = webdav_url(base, username, password, file)?;
    let response = dav_client()?
        .delete(&url)
        .basic_auth(username, Some(password))
        .send()
        .map_err(|e| format!("WebDAV 删除失败：{e}"))?;
    match response.status().as_u16() {
        200 | 204 | 404 => Ok(()),
        401 | 403 => Err("WebDAV 无删除权限".to_string()),
        status => Err(format!("WebDAV 删除失败：HTTP {status}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    /// 极简 WebDAV mock：只处理 GET/PUT/MKCOL，维护 ETag。
    fn mock_server() -> (String, Arc<Mutex<Option<Vec<u8>>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let state = Arc::new(Mutex::new(None::<Vec<u8>>));
        let shared = state.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                let header_end;
                loop {
                    let n = stream.read(&mut chunk).unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        header_end = pos + 4;
                        break;
                    }
                }
                let head = String::from_utf8_lossy(&buf[..header_end]).to_string();
                let method = head.split_whitespace().next().unwrap_or("");
                let mut lines = head.lines();
                lines.next();
                let mut content_length = 0usize;
                let mut if_match: Option<String> = None;
                let mut etag = None;
                for line in lines {
                    let lower = line.to_lowercase();
                    if let Some(value) = lower.strip_prefix("content-length:") {
                        content_length = value.trim().parse().unwrap_or(0);
                    }
                    if let Some(value) = line.to_lowercase().strip_prefix("if-match:") {
                        if_match = Some(value.trim().to_string());
                    }
                    if let Some(value) = line.to_lowercase().strip_prefix("etag:") {
                        etag = Some(value.trim().to_string());
                    }
                }
                let _ = etag;
                let mut body = buf[header_end..].to_vec();
                while body.len() < content_length {
                    let n = stream.read(&mut chunk).unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    body.extend_from_slice(&chunk[..n]);
                }
                let (status, extra) = match method {
                    "GET" => {
                        let guard = shared.lock().unwrap();
                        match guard.as_ref() {
                            Some(data) => ("200 OK", data.clone()),
                            None => ("404 Not Found", Vec::new()),
                        }
                    }
                    "PUT" => {
                        let mut guard = shared.lock().unwrap();
                        let current = guard
                            .as_ref()
                            .map(|_| "\"v1\"".to_string())
                            .unwrap_or_else(|| "\"v0\"".to_string());
                        if let Some(expected) = if_match {
                            if expected != current {
                                ("412 Precondition Failed", Vec::new())
                            } else {
                                *guard = Some(body.clone());
                                ("201 Created", Vec::new())
                            }
                        } else {
                            *guard = Some(body.clone());
                            ("201 Created", Vec::new())
                        }
                    }
                    "MKCOL" => ("201 Created", Vec::new()),
                    "DELETE" => ("204 No Content", Vec::new()),
                    _ => ("405 Method Not Allowed", Vec::new()),
                };
                let response = format!(
                    "HTTP/1.1 {status}\r\nETag: \"v1\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    extra.len()
                );
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.write_all(&extra);
            }
        });
        (format!("http://127.0.0.1:{port}/dav"), state)
    }

    #[test]
    fn icloud_round_trip_and_conflict() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("et-icloud-{stamp}"));
        let path = dir.join("EasyTranslate/auth.sync");
        let remote = RemoteKind::ICloud { path: path.clone() };
        assert!(remote.read().unwrap().is_none());
        assert!(remote.test().unwrap().contains("读写正常"));
        let etag = remote.write(b"hello", None).unwrap();
        assert!(etag.is_some());
        let (bytes, _) = remote.read().unwrap().unwrap();
        assert_eq!(bytes, b"hello");
        std::thread::sleep(std::time::Duration::from_millis(5));
        let newer = remote.write(b"world", None).unwrap().unwrap();
        assert!(remote.write(b"stale", etag.as_deref()).unwrap_err() == ERR_CONFLICT);
        assert_eq!(remote.read().unwrap().unwrap().0, b"world");
        assert!(remote.write(b"next", Some(&newer)).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn archives_legacy_sync_files_without_losing_bytes() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("et-sync-archive-{stamp}"));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(SYNC_FILE), b"legacy-main").unwrap();
        std::fs::write(dir.join("auth.sync 2"), b"legacy-copy").unwrap();
        let remote = RemoteKind::Folder { dir: dir.clone() };
        let backups = remote.archive_legacy(12345).unwrap();
        assert_eq!(backups.len(), 2);
        assert!(remote.read().unwrap().is_none());
        let main_backup = dir.join("auth.sync.legacy-12345.bak");
        let copy_backup = dir.join("auth.sync-2.legacy-12345.bak");
        assert_eq!(std::fs::read(main_backup).unwrap(), b"legacy-main");
        assert_eq!(std::fs::read(copy_backup).unwrap(), b"legacy-copy");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn webdav_round_trip_and_conflict() {
        let (url, _) = mock_server();
        let remote = RemoteKind::WebDav {
            url,
            username: "user".to_string(),
            password: "pass".to_string(),
        };
        assert!(remote.read().unwrap().is_none());
        let etag = remote.write(b"first", None).unwrap();
        assert!(etag.is_some());
        let (bytes, got) = remote.read().unwrap().unwrap();
        assert_eq!(bytes, b"first");
        let stale = remote.write(b"second", Some("\"v0\"")).unwrap_err();
        assert_eq!(stale, ERR_CONFLICT);
        assert!(remote.write(b"second", got.as_deref()).is_ok());
        let message = remote.test().unwrap();
        assert!(message.contains("读写正常"));
    }

    #[test]
    fn rejects_plain_http_and_missing_config() {
        let config =
            serde_json::json!({ "kind": "webdav", "webdav": { "url": "http://example.com/dav" } });
        assert!(RemoteKind::from_config(&config, Some("p".into())).is_err());
        let config =
            serde_json::json!({ "kind": "webdav", "webdav": { "url": "https://dav.example.com" } });
        assert!(RemoteKind::from_config(&config, None).is_err());
    }
}
