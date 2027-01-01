use crate::model::{FileChange, Result};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

pub const MAX_BYTES: u64 = 4 * 1024 * 1024;

// 仅重试 Windows 的共享冲突、字节锁和文件映射占用。权限、文件碰撞和内容变化直接返回。
fn file_io<T>(path: &Path, action: &str, mut attempt: impl FnMut() -> io::Result<T>) -> Result<T> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{ERROR_LOCK_VIOLATION, ERROR_SHARING_VIOLATION, ERROR_USER_MAPPED_FILE};
        let mut delays_ms = [25, 50, 100, 200, 400, 400, 400, 400].into_iter();
        loop {
            let error = match attempt() {
                Ok(value) => return Ok(value),
                Err(error) => error,
            };
            let code = error.raw_os_error().map(|code| code as u32);
            if !matches!(code, Some(ERROR_SHARING_VIOLATION | ERROR_LOCK_VIOLATION | ERROR_USER_MAPPED_FILE)) {
                return Err(format!("无法{action} {}：{error}", path.display()));
            }
            let Some(delay) = delays_ms.next() else {
                return Err(format!("文件仍被其他进程占用，无法{action} {}。请在占用解除后重试。{error}", path.display()));
            };
            std::thread::sleep(std::time::Duration::from_millis(delay));
        }
    }
    #[cfg(not(windows))]
    attempt().map_err(|error| format!("无法{action} {}：{error}", path.display()))
}

pub fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub fn pack(bytes: &[u8]) -> String {
    STANDARD.encode(bytes)
}

pub fn unpack(value: &str) -> Result<Vec<u8>> {
    STANDARD.decode(value).map_err(|_| "备份字节编码损坏，停止恢复。".into())
}

pub fn is_reparse(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    metadata.file_type().is_symlink()
}

pub fn identity(file: &File, path: &Path) -> Result<String> {
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{
            GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
        };
        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
        let ok = unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) };
        if ok == 0 {
            return Err(format!("无法确认文件身份：{}", path.display()));
        }
        if info.nNumberOfLinks > 1 {
            return Err(format!("文件存在多个硬链接，原子替换可能拆分引用，已禁止管理：{}", path.display()));
        }
        Ok(format!("{}:{}:{}", info.dwVolumeSerialNumber, info.nFileIndexHigh, info.nFileIndexLow))
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let metadata = file.metadata().map_err(|error| format!("无法确认文件身份 {}：{error}", path.display()))?;
        if metadata.nlink() > 1 {
            return Err(format!("文件存在多个硬链接，原子替换可能拆分引用，已禁止管理：{}", path.display()));
        }
        Ok(format!("{}:{}", metadata.dev(), metadata.ino()))
    }
    #[cfg(not(any(windows, unix)))]
    {
        let _ = file;
        Ok(path.to_string_lossy().into_owned())
    }
}

pub fn read(path: &Path) -> Result<Option<(Vec<u8>, String)>> {
    read_limited(path, MAX_BYTES)
}

// 迁移包包含多份配置，独立限制总大小，仍执行相同的链接和文件身份检查。
pub(crate) fn read_limited(path: &Path, limit: u64) -> Result<Option<(Vec<u8>, String)>> {
    file_io(path, "读取", || read_once(path, limit))
}

// 每次重试都重新打开并从头读取，避免拼接锁定前后的两份内容。
fn read_once(path: &Path, limit: u64) -> io::Result<Option<(Vec<u8>, String)>> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    if !metadata.is_file() || is_reparse(&metadata) {
        return Err(io::Error::other("目标不是普通文件，拒绝读取或覆盖。"));
    }
    if metadata.len() > limit {
        return Err(io::Error::other(format!("文件超过 {} MiB 支持上限。", limit / 1024 / 1024)));
    }
    let mut file = File::open(path)?;
    let file_identity = identity(&file, path).map_err(io::Error::other)?;
    let mut bytes = Vec::new();
    (&mut file).take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(io::Error::other("读取过程中文件超过大小限制。"));
    }
    Ok(Some((bytes, file_identity)))
}

pub fn identity_at(path: &Path) -> Result<Option<String>> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.to_string()),
    };
    if !metadata.is_file() || is_reparse(&metadata) {
        return Err("待清理路径已不是普通文件，拒绝清理。".into());
    }
    let file = File::open(path).map_err(|e| e.to_string())?;
    identity(&file, path).map(Some)
}

#[derive(Clone, Copy)]
pub enum Encoding {
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
}

pub struct Text {
    pub value: String,
    encoding: Encoding,
    crlf: bool,
}

impl Text {
    pub fn decode(bytes: &[u8], profile: bool) -> Result<Self> {
        let (encoding, content) = if bytes.starts_with(&[0xff, 0xfe]) {
            (Encoding::Utf16Le, &bytes[2..])
        } else if bytes.starts_with(&[0xfe, 0xff]) {
            (Encoding::Utf16Be, &bytes[2..])
        } else if bytes.starts_with(&[0xef, 0xbb, 0xbf]) {
            (Encoding::Utf8Bom, &bytes[3..])
        } else {
            (Encoding::Utf8, bytes)
        };
        let value = match encoding {
            Encoding::Utf16Le | Encoding::Utf16Be => {
                if !profile || content.len() % 2 != 0 {
                    return Err("配置必须为 UTF-8；profile 的 UTF-16 编码也必须完整。".into());
                }
                let words: Vec<u16> = content.chunks_exact(2).map(|b| {
                    if matches!(encoding, Encoding::Utf16Le) {
                        u16::from_le_bytes([b[0], b[1]])
                    } else {
                        u16::from_be_bytes([b[0], b[1]])
                    }
                }).collect();
                String::from_utf16(&words).map_err(|_| "profile UTF-16 编码无效。")?
            }
            _ => String::from_utf8(content.to_vec())
                .map_err(|_| "文件不是有效 UTF-8；不会猜测编码后覆盖。")?,
        };
        let crlf = value.contains("\r\n");
        Ok(Self { value, encoding, crlf })
    }

    pub fn encode(&self, value: &str) -> Vec<u8> {
        let normalized = value.replace("\r\n", "\n");
        let text = if self.crlf { normalized.replace('\n', "\r\n") } else { normalized };
        self.encode_exact(&text)
    }

    // profile 使用原样编码，避免把未修改区域中的混合换行一并重写。
    pub fn encode_exact(&self, text: &str) -> Vec<u8> {
        match self.encoding {
            Encoding::Utf8 => text.as_bytes().to_vec(),
            Encoding::Utf8Bom => [vec![0xef, 0xbb, 0xbf], text.as_bytes().to_vec()].concat(),
            Encoding::Utf16Le => [vec![0xff, 0xfe], text.encode_utf16().flat_map(u16::to_le_bytes).collect()].concat(),
            Encoding::Utf16Be => [vec![0xfe, 0xff], text.encode_utf16().flat_map(u16::to_be_bytes).collect()].concat(),
        }
    }
}

pub fn ensure_parent(path: &Path) -> Result<()> {
    let parent = path.parent().ok_or("文件没有有效父目录。")?;
    if !parent.is_dir() {
        return Err(format!("目标目录不存在，请先手动创建：{}", parent.display()));
    }
    Ok(())
}

pub fn capture(path: &Path, after: Option<Vec<u8>>) -> Result<FileChange> {
    ensure_parent(path)?;
    let current = read(path)?;
    Ok(FileChange {
        path: path.to_owned(),
        before: current.as_ref().map(|(b, _)| pack(b)),
        after: after.as_deref().map(pack),
        before_identity: current.map(|(_, identity)| identity),
    })
}

pub fn verify(change: &FileChange) -> Result<()> {
    file_io(&change.path, "核对文件", || verify_once(change))
}

// 校验和写入属于同一次尝试，等待锁释放后即使内容相同也不能覆盖换过身份的文件。
fn verify_once(change: &FileChange) -> io::Result<()> {
    let current = read_once(&change.path, MAX_BYTES)?;
    if current.as_ref().map(|(b, _)| pack(b)) != change.before
        || current.as_ref().map(|(_, identity)| identity) != change.before_identity.as_ref()
    {
        return Err(io::Error::other("文件在生成操作计划后被外部修改或替换，请刷新清单后重试。"));
    }
    Ok(())
}

// 原子替换仅覆盖单个文件；跨文件一致性由恢复日志负责，不冒充数据库事务。
pub fn replace_tracked(change: &FileChange, on_created: impl FnOnce(&File) -> Result<()>) -> Result<()> {
    let path = &change.path;
    ensure_parent(path)?;
    if let Some(encoded) = &change.after {
        let bytes = unpack(encoded)?;
        if bytes.len() as u64 > MAX_BYTES { return Err("目标内容超过单文件大小限制。".into()); }
        let parent = path.parent().ok_or("缺少目标目录。")?;
        let stage: PathBuf = parent.join(format!(".cli-panel-{}.tmp", uuid::Uuid::new_v4()));
        let mut owned_identity = None;
        let result = (|| {
            // 保留独占新建与原子发布，文件权限按所在目录正常继承。
            let mut file = OpenOptions::new().read(true).write(true).create_new(true).open(&stage)
                .map_err(|e| format!("无法创建临时文件：{e}"))?;
            owned_identity = Some(identity(&file, &stage)?);
            on_created(&file)?;
            file.write_all(&bytes).and_then(|_| file.sync_all()).map_err(|e| e.to_string())?;
            drop(file);
            publish(&stage, change)
        })();
        if result.is_err() {
            if let Some(owned) = owned_identity {
                if let Some(current) = identity_at(&stage)? {
                    if current != owned {
                        return Err(format!("临时路径身份发生变化，拒绝清理碰撞文件：{}", stage.display()));
                    }
                    fs::remove_file(&stage).map_err(|cleanup| {
                        format!("写入失败且临时文件无法清理：{}；{cleanup}", stage.display())
                    })?;
                }
            }
        }
        result
    } else {
        file_io(path, "删除", || {
            verify_once(change)?;
            fs::remove_file(path)
        })
    }
}

fn publish(stage: &Path, change: &FileChange) -> Result<()> {
    let target = &change.path;
    if change.before.is_none() {
        verify(change)?;
        return rename_new(stage, target);
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::ReplaceFileW;
        let src: Vec<u16> = stage.as_os_str().encode_wide().chain(Some(0)).collect();
        let dst: Vec<u16> = target.as_os_str().encode_wide().chain(Some(0)).collect();
        file_io(target, "原子替换", || {
            verify_once(change)?;
            let result = unsafe {
                ReplaceFileW(dst.as_ptr(), src.as_ptr(), std::ptr::null(), 0,
                    std::ptr::null(), std::ptr::null())
            };
            if result == 0 { return Err(io::Error::last_os_error()); }
            Ok(())
        })
    }
    #[cfg(not(windows))]
    {
        verify(change)?;
        fs::rename(stage, target).map_err(|e| e.to_string())
    }
}

pub fn rename_new(source: &Path, target: &Path) -> Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::{MoveFileExW, MOVEFILE_WRITE_THROUGH};
        let from: Vec<u16> = source.as_os_str().encode_wide().chain(Some(0)).collect();
        let to: Vec<u16> = target.as_os_str().encode_wide().chain(Some(0)).collect();
        // 每次发布都要求目标不存在，重试期间若已有同名文件则由系统拒绝覆盖。
        file_io(target, "无覆盖发布", || {
            if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), MOVEFILE_WRITE_THROUGH) } == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        })
    }
    #[cfg(not(windows))]
    {
        if target.exists() { return Err("发布目标已存在，拒绝覆盖。".into()); }
        fs::rename(source, target).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
#[test]
fn publishing_rechecks_identity_even_when_the_replacement_has_identical_bytes() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("profile.ps1");
    fs::write(&path, "原始内容").unwrap();
    let change = capture(&path, Some("更新内容".as_bytes().to_vec())).unwrap();
    // 在准备临时文件后替换目标，保留原文件以免系统复用其文件编号。
    let result = replace_tracked(&change, |_| {
        fs::rename(&path, directory.path().join("original.ps1")).unwrap();
        fs::write(&path, "原始内容").unwrap();
        Ok(())
    });
    assert!(result.unwrap_err().contains("外部修改或替换"));
    assert_eq!(fs::read_to_string(path).unwrap(), "原始内容");
}
