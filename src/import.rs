//! Only outbound fields are imported. Never apply listeners from an external YAML.
use crate::model::Server;
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::{ffi::OsString, fs, os::windows::ffi::OsStringExt, path::Path};
use windows_sys::Win32::UI::{Controls::Dialogs::*, Input::KeyboardAndMouse::GetActiveWindow};

pub fn pick_yaml() -> Result<Option<Server>> {
    let mut file = vec![0u16; 32768];
    let filter: Vec<_> = "Hysteria 2 配置 (*.yaml;*.yml)\0*.yaml;*.yml\0\0"
        .encode_utf16()
        .collect();
    // SAFETY: buffers remain live during the synchronous system dialog.
    unsafe {
        let mut opts = OPENFILENAMEW {
            lStructSize: size_of::<OPENFILENAMEW>() as u32,
            hwndOwner: GetActiveWindow(),
            lpstrFilter: filter.as_ptr(),
            lpstrFile: file.as_mut_ptr(),
            nMaxFile: file.len() as u32,
            Flags: OFN_EXPLORER
                | OFN_FILEMUSTEXIST
                | OFN_PATHMUSTEXIST
                | OFN_NOCHANGEDIR
                | OFN_HIDEREADONLY,
            ..Default::default()
        };
        if GetOpenFileNameW(&mut opts) == 0 {
            ensure!(CommDlgExtendedError() == 0, "无法打开文件选择窗口");
            return Ok(None);
        }
    }
    let path =
        OsString::from_wide(&file[..file.iter().position(|&n| n == 0).context("未选择文件")?]);
    read_yaml(Path::new(&path)).map(Some)
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Client {
    server: String,
    auth: String,
    tls: Tls,
    bandwidth: Rate,
    obfs: Obfs,
}
#[derive(Default, Deserialize)]
#[serde(default)]
struct Tls {
    sni: String,
    ca: String,
    insecure: bool,
    #[serde(rename = "pinSHA256")]
    pin: String,
    cert: String,
    key: String,
}
#[derive(Default, Deserialize)]
#[serde(default)]
struct Rate {
    up: String,
    down: String,
}
#[derive(Default, Deserialize)]
#[serde(default)]
struct Obfs {
    #[serde(rename = "type")]
    kind: String,
    salamander: Salamander,
}
#[derive(Default, Deserialize)]
#[serde(default)]
struct Salamander {
    password: String,
}

fn limited_file(path: &Path) -> Result<String> {
    let meta = fs::metadata(path).context("无法读取文件，请检查路径或访问权限")?;
    ensure!(
        meta.is_file() && meta.len() <= 131072,
        "文件最大支持 128 KiB"
    );
    fs::read_to_string(path).context("配置或证书必须是 UTF-8 文本")
}

fn read_ca(source: &Path, name: &str) -> Result<String> {
    // Never follow an arbitrary UNC path or a symlink in an untrusted configuration.
    use std::{
        os::windows::fs::MetadataExt,
        path::{Component, Prefix},
    };
    let parent = source.parent().context("找不到配置目录")?;
    let supplied = Path::new(name);
    // Compare the directories lexically, before issuing any filesystem call.
    // Even for an absolute path we only ever open a child of the user-picked
    // YAML directory. Never canonicalize a network path from the YAML.
    let filename = if supplied.is_absolute() {
        ensure!(
            matches!(supplied.components().next(),Some(Component::Prefix(p)) if matches!(p.kind(),Prefix::Disk(_)))
                && supplied.parent() == Some(parent),
            "CA 必须与 YAML 位于同一文件夹"
        );
        supplied
            .file_name()
            .and_then(|s| s.to_str())
            .context("CA 文件名无效")?
    } else {
        name.strip_prefix("./")
            .or_else(|| name.strip_prefix(".\\"))
            .unwrap_or(name)
    };
    ensure!(
        !filename.is_empty() && !filename.contains(['/', '\\', ':']),
        "CA 只支持 YAML 同目录的文件名"
    );
    let cert = parent.join(filename);
    ensure!(
        matches!(
            cert.extension()
                .and_then(|v| v.to_str())
                .map(str::to_ascii_lowercase)
                .as_deref(),
            Some("pem" | "crt" | "cer")
        ),
        "请选择使用 PEM、CRT 或 CER 证书的配置"
    );
    let attributes = fs::symlink_metadata(&cert)
        .context("请将 CA 证书与 YAML 放在同一文件夹")?
        .file_attributes();
    ensure!(
        attributes & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT == 0,
        "请使用同目录的 CA 文件"
    );
    let resolved = fs::canonicalize(&cert).context("请将 CA 证书与 YAML 放在同一文件夹")?;
    ensure!(
        resolved.parent() == Some(fs::canonicalize(parent)?.as_path()),
        "CA 必须与 YAML 位于同一文件夹"
    );
    let pem = limited_file(&resolved)?;
    ensure!(!pem.trim().is_empty(), "CA 证书文件为空");
    Ok(pem)
}

pub fn read_yaml(path: &Path) -> Result<Server> {
    let data = limited_file(path)?;
    // Parser errors may include the original auth string.
    let c: Client = serde_yaml_ng::from_str(&data)
        .map_err(|_| anyhow::anyhow!("无法解析 Hysteria 2 客户端 YAML，请核对字段和缩进"))?;
    ensure!(
        !c.server.is_empty() && !c.auth.is_empty(),
        "需要 Hysteria 2 客户端格式的 server 和 auth 字段"
    );
    ensure!(
        c.tls.cert.is_empty() && c.tls.key.is_empty(),
        "暂不支持双向认证配置，请保留原有安全要求"
    );
    ensure!(
        !c.tls.insecure || !c.tls.ca.is_empty() || !c.tls.pin.trim().is_empty(),
        "此配置关闭了证书验证，请提供同目录的 CA 证书"
    );
    let ca_pem = if c.tls.ca.is_empty() {
        String::new()
    } else {
        read_ca(path, &c.tls.ca)?
    };
    let address = c.server.trim();
    let (host, port) = if address.starts_with('[') && address.ends_with(']')
        || address.parse::<std::net::Ipv6Addr>().is_ok()
    {
        (address, 443)
    } else if let Some((host, port)) = address.rsplit_once(':') {
        ensure!(
            !port.contains(['-', ',']),
            "暂不支持端口跳跃，请指定一个端口"
        );
        (host, port.parse::<u16>().context("端口无效")?)
    } else {
        (address, 443)
    };
    let s = Server {
        name: path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
        host: host.trim_matches(['[', ']']).to_owned(),
        port,
        password: c.auth,
        sni: c.tls.sni,
        obfs: c.obfs.kind,
        obfs_password: c.obfs.salamander.password,
        ca_pem,
        fingerprint: c.tls.pin,
        up: c.bandwidth.up,
        down: c.bandwidth.down,
    };
    s.validate()?;
    Ok(s)
}

#[cfg(test)]
mod tests;
