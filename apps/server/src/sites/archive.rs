//! 只把校验完整的静态产物写入隔离暂存目录，路径与解压行为不交给 ZIP 的默认解包逻辑。
use crate::error::ApiError;
use crate::uploads::capacity::full as storage_full;
use axum::http::StatusCode;
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, Read, Seek, SeekFrom, Write};
use std::path::Path;
use tokio_util::sync::CancellationToken;
use unicode_normalization::UnicodeNormalization;
use zip::CompressionMethod;
use zip::read::{ArchiveOffset, Config, OwnedZipFileEntry, ZipReadOptions};
use zip::unstable::format::blocks::Zip64CentralDirectoryEndLocator;
use zip::unstable::read::ZipIterable;

use super::check_running;

// 限制文件系统操作与 ZIP 目录元数据的工作量，文件内容容量仍由实际磁盘决定。
const MAX_ENTRIES: usize = 10_000;
const MAX_PATH_NODES: usize = 32_000;
const MAX_PATH_BYTES: usize = 1_024;
const MAX_DEPTH: usize = 32;
const MAX_METADATA_BYTES: u64 = 24 * 1024 * 1024;
const MAX_METADATA_OPERATIONS: u32 = 300_000;

#[derive(Debug)]
pub(super) struct Archive {
    pub(super) size: u64,
    pub(super) file_count: u32,
}

fn invalid(message: &'static str) -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, "SITE_INVALID_ARCHIVE", message)
}

fn disk(error: io::Error) -> ApiError {
    if error.kind() == io::ErrorKind::StorageFull {
        storage_full()
    } else {
        ApiError::from(error)
    }
}

fn portable_component(component: &str) -> bool {
    if component.is_empty()
        || component.len() > 255
        || matches!(component, "." | "..")
        || component.ends_with(['.', ' '])
        || component.chars().any(|c| {
            c.is_control()
                || matches!(
                    c,
                    '\\' | ':' | '<' | '>' | '"' | '|' | '?' | '*' | '%' | '#'
                )
        })
    {
        return false;
    }
    let stem = component
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end_matches(' ');
    let stem = stem.to_ascii_uppercase();
    !matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) && !stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"))
        .is_some_and(|suffix| {
            matches!(
                suffix,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
}

fn sensible_path(relative: &str) -> bool {
    relative.len() <= MAX_PATH_BYTES
        && relative.split('/').count() <= MAX_DEPTH
        && relative.split('/').all(portable_component)
}

fn public_component(component: &str) -> bool {
    if component.starts_with('.') && component != ".well-known" {
        return false;
    }
    let name = component.to_ascii_lowercase();
    !matches!(
        name.as_str(),
        "id_rsa"
            | "id_dsa"
            | "id_ecdsa"
            | "id_ed25519"
            | "authorized_keys"
            | "known_hosts"
            | "credentials.json"
            | "secrets.json"
            | "service-account.json"
            | "service_account.json"
    ) && !name.rsplit_once('.').is_some_and(|(_, extension)| {
        matches!(
            extension,
            "pem" | "key" | "p8" | "p12" | "pfx" | "ppk" | "jks" | "keystore"
        )
    })
}

/// HTTP 资源路径与解包文件使用同一规则，拒绝文件系统或 URL 解释有歧义的名称。
pub(super) fn safe_path(relative: &str) -> bool {
    sensible_path(relative) && relative.split('/').all(public_component)
}

fn discarded_metadata(path: &str) -> bool {
    path.split('/').next() == Some("__MACOSX")
        || matches!(
            path.rsplit('/').next(),
            Some(".DS_Store" | "Thumbs.db" | "desktop.ini")
        )
}

fn path_key(path: &str) -> String {
    // Unicode 规范化和大小写都要参与冲突检查，避免文件系统将两个输入写到同一目标。
    path.nfc()
        .flat_map(char::to_lowercase)
        .flat_map(char::to_uppercase)
        .nfc()
        .collect()
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Kind {
    File,
    Directory,
    Ancestor,
}

fn insert_path<'a>(
    paths: &mut HashMap<String, (&'a str, Kind)>,
    relative: &'a str,
    kind: Kind,
) -> Result<(), ApiError> {
    match paths.entry(path_key(relative)) {
        std::collections::hash_map::Entry::Vacant(path) => {
            path.insert((relative, kind));
        }
        std::collections::hash_map::Entry::Occupied(mut path) => {
            let (prior, prior_kind) = *path.get();
            if relative != prior || kind == Kind::File || prior_kind == Kind::File {
                return Err(invalid("archive contains conflicting paths"));
            }
            if kind == Kind::Directory {
                if prior_kind == Kind::Directory {
                    return Err(invalid("archive contains conflicting paths"));
                }
                path.insert((relative, kind));
            }
        }
    }
    if paths.len() > MAX_PATH_NODES {
        return Err(invalid("archive has too many paths"));
    }
    Ok(())
}

#[derive(Debug)]
struct Entry {
    metadata: OwnedZipFileEntry,
    path: String,
    directory: bool,
    size: u64,
}

fn entry(metadata: OwnedZipFileEntry) -> Result<Option<Entry>, ApiError> {
    if metadata.encrypted()
        || !matches!(
            metadata.compression(),
            CompressionMethod::Stored | CompressionMethod::Deflated
        )
    {
        return Err(invalid("unsupported archive compression or encryption"));
    }
    let directory = metadata.is_dir();
    let expected_type = if directory { 0o040_000 } else { 0o100_000 };
    if metadata.unix_mode().is_some_and(|mode| {
        let file_type = mode & 0o170_000;
        file_type != 0 && file_type != expected_type
    }) || (directory && metadata.size() != 0)
    {
        return Err(invalid("archive entry is not a regular file or directory"));
    }
    let original = metadata
        .name()
        .map_err(|_| invalid("invalid archive path encoding"))?;
    let relative = original.strip_suffix('/').unwrap_or(&original);
    if !sensible_path(relative) {
        return Err(invalid("archive contains an unsafe path"));
    }
    if discarded_metadata(relative) {
        return Ok(None);
    }
    if !safe_path(relative) {
        return Err(invalid("archive contains a private or unsafe path"));
    }
    let path = relative.to_owned();
    let size = metadata.size();
    Ok(Some(Entry {
        metadata,
        path,
        directory,
        size,
    }))
}

fn contains_index(entries: &[Entry], name: &str) -> bool {
    entries
        .iter()
        .any(|entry| !entry.directory && entry.path == name && entry.size > 0)
}

fn unwrap_site(entries: &mut Vec<Entry>) -> Result<(), ApiError> {
    if contains_index(entries, "index.html") {
        return Ok(());
    }
    let wrapper = entries
        .iter()
        .find_map(|entry| entry.path.split_once('/').map(|(first, _)| first))
        .ok_or_else(|| invalid("archive must contain a nonempty index.html"))?;
    let prefix = format!("{wrapper}/");
    if !contains_index(entries, &format!("{prefix}index.html")) {
        return Err(invalid("archive must contain a nonempty index.html"));
    }
    let wrapper = wrapper.to_owned();
    entries.retain(|entry| !(entry.directory && entry.path == wrapper));
    for entry in entries {
        let path = entry
            .path
            .strip_prefix(&prefix)
            .ok_or_else(|| invalid("archive contains more than one site root"))?;
        entry.path = path.to_owned();
    }
    Ok(())
}

fn tree(entries: &[Entry]) -> Result<HashMap<String, (&str, Kind)>, ApiError> {
    let mut paths = HashMap::new();
    for entry in entries {
        let kind = if entry.directory {
            Kind::Directory
        } else {
            Kind::File
        };
        for (offset, _) in entry.path.match_indices('/') {
            insert_path(&mut paths, &entry.path[..offset], Kind::Ancestor)?;
        }
        insert_path(&mut paths, &entry.path, kind)?;
    }
    Ok(paths)
}

struct Plan {
    entries: Vec<Entry>,
    needed: u64,
}

fn plan(archive: &mut ZipIterable<impl Read + Seek>, unit: u64) -> Result<Plan, ApiError> {
    if unit == 0 {
        return Err(ApiError::internal("invalid disk allocation size"));
    }
    let count = archive.len();
    if count > MAX_ENTRIES {
        return Err(invalid("archive has too many entries"));
    }
    let files = archive
        .files()
        .map_err(|_| invalid("invalid archive structure"))?;
    let mut entries = Vec::with_capacity(count);
    let mut ranges = Vec::with_capacity(count);
    let mut names = HashSet::with_capacity(count);
    let mut central_start = None;
    while let Some(file) = files.next() {
        let metadata =
            OwnedZipFileEntry::from(file.map_err(|_| invalid("invalid archive structure"))?);
        if !names.insert(metadata.name_raw().to_owned()) {
            return Err(invalid("archive contains duplicate entries"));
        }
        let start = metadata.header_start();
        let central = *central_start.get_or_insert_with(|| metadata.central_header_start());
        let end = {
            let source = metadata
                .as_ref()
                .with_reader(files.reader_mut(), ZipReadOptions::new())
                .map_err(|_| invalid("unreadable archive entry"))?;
            source
                .data_start()
                .and_then(|offset| offset.checked_add(source.compressed_size()))
                .filter(|end| *end <= central)
                .ok_or_else(|| invalid("invalid archive entry position"))?
        };
        ranges.push((start, end));
        if let Some(entry) = entry(metadata)? {
            entries.push(entry);
        }
    }
    ranges.sort_unstable();
    if ranges.windows(2).any(|pair| pair[0].1 > pair[1].0) {
        return Err(invalid("archive contains overlapping entries"));
    }
    unwrap_site(&mut entries)?;
    let paths = tree(&entries)?;
    let directories = paths
        .values()
        .filter(|(_, kind)| *kind != Kind::File)
        .count();
    // 每个目录至少占一个分配单元。按条目再预留目录记录与 inode 等开销，防止小文件漏算。
    let metadata = u64::try_from(directories + entries.len())
        .ok()
        .and_then(|count| count.checked_mul(unit))
        .ok_or_else(storage_full)?;
    let needed = entries.iter().try_fold(metadata, |sum, entry| {
        entry
            .size
            .div_ceil(unit)
            .checked_mul(unit)
            .and_then(|bytes| sum.checked_add(bytes))
            .ok_or_else(storage_full)
    })?;
    Ok(Plan { entries, needed })
}

#[derive(Clone, Copy)]
struct Work {
    bytes: u64,
    operations: u32,
}

impl Default for Work {
    fn default() -> Self {
        Self {
            bytes: MAX_METADATA_BYTES,
            operations: MAX_METADATA_OPERATIONS,
        }
    }
}

struct Reader<'a> {
    inner: BufReader<File>,
    work: &'a Cell<Work>,
    stop: &'a CancellationToken,
}

impl Reader<'_> {
    fn account(&self, bytes: u64) -> io::Result<()> {
        if self.stop.is_cancelled() {
            return Err(io::Error::other("archive processing was stopped"));
        }
        let Work {
            bytes: remaining,
            operations,
        } = self.work.get();
        self.work.set(Work {
            bytes: remaining.checked_sub(bytes).ok_or_else(work_exhausted)?,
            operations: operations.checked_sub(1).ok_or_else(work_exhausted)?,
        });
        Ok(())
    }
}

fn work_exhausted() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "archive metadata exceeds the inspection bound",
    )
}

fn check_end_records(reader: &mut BufReader<File>) -> Result<(), ApiError> {
    const END_SIZE: usize = 22;
    const LOCATOR_SIZE: usize = 20;
    // 涵盖解包库向后搜索的全部 ZIP 注释和之前的定位器。
    const MAX_END_READ: u64 = 128 * 1024;
    const MAX_ZIP64_RECORD: u64 = 56 + 16 * 1024;

    let size = reader.seek(SeekFrom::End(0)).map_err(disk)?;
    let start = size.saturating_sub(MAX_END_READ);
    let mut tail = vec![0; usize::try_from(size - start).map_err(|_| work_exhausted())?];
    reader.seek(SeekFrom::Start(start)).map_err(disk)?;
    reader.read_exact(&mut tail).map_err(disk)?;
    for (offset, end) in tail.windows(END_SIZE).enumerate().skip(LOCATOR_SIZE) {
        if !end.starts_with(b"PK\x05\x06")
            || (end[10..12] != [0xff; 2] && end[12..16] != [0xff; 4] && end[16..20] != [0xff; 4])
        {
            continue;
        }
        let locator_offset = offset - LOCATOR_SIZE;
        let Ok(locator) =
            Zip64CentralDirectoryEndLocator::parse(&mut &tail[locator_offset..offset])
        else {
            continue;
        };
        // 解包库在读取 ZIP64 扩展区之前先分配对应内存，不能只依靠读取量上限。
        let locator_position =
            start + u64::try_from(locator_offset).map_err(|_| work_exhausted())?;
        if locator_position.saturating_sub(locator.end_of_central_directory_offset)
            > MAX_ZIP64_RECORD
        {
            return Err(invalid("ZIP64 directory metadata is too large"));
        }
    }
    Ok(())
}

impl Read for Reader<'_> {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        // 限制解析器扫描异常目录的工作量，同时允许分块读取合法的大文件内容。
        let work = self.work.get();
        if work.operations == 0 || work.bytes == 0 {
            return Err(work_exhausted());
        }
        let limit = output
            .len()
            .min(usize::try_from(work.bytes).unwrap_or(usize::MAX));
        let read = self.inner.read(&mut output[..limit])?;
        self.account(u64::try_from(read).map_err(|_| work_exhausted())?)?;
        Ok(read)
    }
}

impl Seek for Reader<'_> {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.account(0)?;
        self.inner.seek(position)
    }
}

fn open<'a>(
    archive: &Path,
    work: &'a Cell<Work>,
    stop: &'a CancellationToken,
) -> Result<ZipIterable<Reader<'a>>, ApiError> {
    check_running(stop)?;
    let mut inner = BufReader::new(File::open(archive).map_err(disk)?);
    check_end_records(&mut inner)?;
    let config = Config {
        archive_offset: ArchiveOffset::Known(0),
    };
    // 按条目解析以便先检查数量，避免解析器按未验证的目录总数分配内存。
    ZipIterable::try_new(Reader { inner, work, stop }, config)
        .map(|archive| archive.enforce_header_consistency(true))
        .map_err(|_| invalid("could not read the ZIP archive"))
}

/// 先测量解压工作需要的空间，让服务端在写文件前统一预留。
pub(super) fn required_space(
    archive: &Path,
    allocation_unit: u64,
    stop: &CancellationToken,
) -> Result<u64, ApiError> {
    let work = Cell::new(Work::default());
    let mut archive = open(archive, &work, stop)?;
    Ok(plan(&mut archive, allocation_unit)?.needed)
}

fn extract_entry(
    data: &mut (impl Read + Seek),
    destination: &Path,
    entry: &Entry,
    buffer: &mut [u8],
    stop: &CancellationToken,
) -> Result<(), ApiError> {
    check_running(stop)?;
    let path = destination.join(&entry.path);
    let mut source = entry
        .metadata
        .as_ref()
        .with_reader(data, ZipReadOptions::new())
        .map_err(|_| invalid("unreadable archive entry"))?;
    if entry.directory {
        if source
            .read(buffer)
            .map_err(|_| invalid("invalid directory entry in archive"))?
            != 0
        {
            return Err(invalid("invalid directory entry in archive"));
        }
        fs::create_dir_all(path).map_err(disk)?;
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(disk)?;
    }
    let mut output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(disk)?;
    let mut remaining = entry.size;
    // 必须读取到 EOF 才触发 CRC 校验，且在校验实际长度之前不能写入多出的字节。
    loop {
        check_running(stop)?;
        let count = source
            .read(buffer)
            .map_err(|_| invalid("archive entry is corrupt"))?;
        if count == 0 {
            break;
        }
        remaining = remaining
            .checked_sub(
                u64::try_from(count).map_err(|_| invalid("archive entry size is invalid"))?,
            )
            .ok_or_else(|| invalid("archive entry size does not match"))?;
        output.write_all(&buffer[..count]).map_err(disk)?;
    }
    if remaining != 0 {
        return Err(invalid("archive entry size does not match"));
    }
    output.sync_all().map_err(disk)?;
    Ok(())
}

#[cfg(unix)]
fn sync_directories(directory: &Path, stop: &CancellationToken) -> Result<(), ApiError> {
    check_running(stop)?;
    // 文件本身已同步。由内向外同步目录，确保登记版本时文件名也已持久化。
    for entry in fs::read_dir(directory).map_err(disk)? {
        let entry = entry.map_err(disk)?;
        if entry.file_type().map_err(disk)?.is_dir() {
            sync_directories(&entry.path(), stop)?;
        }
    }
    File::open(directory)
        .and_then(|file| file.sync_all())
        .map_err(disk)
}

/// 调用方仅在全量成功后才登记并发布该版本，失败时删除整个暂存目录。
pub(super) fn extract(
    archive: &Path,
    destination: &Path,
    allowed_bytes: u64,
    stop: &CancellationToken,
) -> Result<Archive, ApiError> {
    let work = Cell::new(Work::default());
    let mut zip = open(archive, &work, stop)?;
    let unit = fs4::allocation_granularity(destination).map_err(disk)?;
    let plan = plan(&mut zip, unit)?;
    let free = fs4::available_space(destination).map_err(disk)?;
    if plan.needed > allowed_bytes.min(free) {
        return Err(storage_full());
    }
    let files = zip
        .files()
        .map_err(|_| invalid("invalid archive structure"))?;
    let data = &mut files.reader_mut().inner;
    let mut asset = Archive {
        size: 0,
        file_count: 0,
    };
    let mut buffer = vec![0_u8; 64 * 1024];
    for entry in &plan.entries {
        extract_entry(data, destination, entry, &mut buffer, stop)?;
        if !entry.directory {
            asset.size += entry.size;
            asset.file_count += 1;
        }
    }
    #[cfg(unix)]
    sync_directories(destination, stop)?;
    Ok(asset)
}

#[cfg(test)]
mod tests {
    use super::*;
    use zip::ZipWriter;
    use zip::write::SimpleFileOptions;

    fn package(path: &Path, files: &[(&str, &[u8])], method: CompressionMethod) {
        let mut writer = ZipWriter::new(File::create(path).unwrap());
        let options = SimpleFileOptions::default().compression_method(method);
        for (path, bytes) in files {
            writer.start_file(*path, options).unwrap();
            writer.write_all(bytes).unwrap();
        }
        writer.finish().unwrap();
    }

    #[test]
    fn extracts_a_single_wrapped_site_and_reserves_block_rounded_space() {
        let root = tempfile::tempdir().unwrap();
        let archive = root.path().join("site.zip");
        let destination = root.path().join("files");
        fs::create_dir(&destination).unwrap();
        package(
            &archive,
            &[
                ("dist/index.html", b"<title>Static site</title>"),
                ("dist/assets/app.js", b"console.log('loaded')"),
                ("dist/.well-known/example", b"record"),
                ("dist/.DS_Store", b"ignored"),
                ("__MACOSX/dist/._index.html", b"ignored"),
            ],
            CompressionMethod::Deflated,
        );
        let unit = fs4::allocation_granularity(&destination).unwrap();
        let stop = CancellationToken::new();
        let reserved = required_space(&archive, unit, &stop).unwrap();
        assert_eq!(reserved, 8 * unit);
        assert_eq!(
            extract(&archive, &destination, reserved - 1, &stop)
                .unwrap_err()
                .code,
            "STORAGE_FULL"
        );
        assert!(fs::read_dir(&destination).unwrap().next().is_none());
        let result = extract(&archive, &destination, reserved, &stop).unwrap();
        assert_eq!(result.file_count, 3);
        assert_eq!(result.size, 53);
        assert_eq!(
            fs::read(destination.join("index.html")).unwrap(),
            b"<title>Static site</title>"
        );
        assert_eq!(
            fs::read(destination.join("assets/app.js")).unwrap(),
            b"console.log('loaded')"
        );
        assert!(!destination.join("dist").exists());
        assert!(!destination.join(".DS_Store").exists());
    }

    #[test]
    fn rejects_ambiguous_names_and_non_public_components_before_writing() {
        for path in [
            "../notes",
            "images//cover.jpg",
            "/image.png",
            "a\\b",
            "a%2fb",
            "x/.git/config",
            ".env.local",
            "config/service-account.json",
            "config/cert.PEM",
            "foo/CON.txt",
            "NUL .log",
            "file. ",
            "a/.",
        ] {
            assert!(!safe_path(path), "{path}");
        }
        assert!(safe_path(".well-known/声明.txt"));
        let root = tempfile::tempdir().unwrap();
        let archive = root.path().join("site.zip");
        let stop = CancellationToken::new();
        for (first, second) in [
            ("images/A.png", "images/a.png"),
            ("images/Café.svg", "images/Cafe\u{301}.svg"),
            ("assets", "assets/logo.svg"),
            ("styles/app.css", "Styles/base.css"),
            ("public.data", ".env.production"),
        ] {
            package(
                &archive,
                &[
                    ("index.html", b"<p>Site</p>"),
                    (first, b"entry"),
                    (second, b"entry"),
                ],
                CompressionMethod::Stored,
            );
            assert_eq!(
                required_space(&archive, 4096, &stop).unwrap_err().code,
                "SITE_INVALID_ARCHIVE",
                "{first} {second}"
            );
        }
    }

    #[test]
    fn requires_canonical_index_and_rejects_nonregular_files() {
        let root = tempfile::tempdir().unwrap();
        let archive = root.path().join("site.zip");
        let stop = CancellationToken::new();
        for files in [
            [
                ("dist/index.html", b"Site".as_slice()),
                ("outside.js", b"unclear root"),
            ],
            [("index.html", b"".as_slice()), ("app.js", b"non-empty")],
            [("Index.html", b"Site".as_slice()), ("app.js", b"non-empty")],
        ] {
            package(&archive, &files, CompressionMethod::Stored);
            assert_eq!(
                required_space(&archive, 4096, &stop).unwrap_err().code,
                "SITE_INVALID_ARCHIVE"
            );
        }
        let mut writer = ZipWriter::new(File::create(&archive).unwrap());
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        writer.start_file("index.html", options).unwrap();
        writer.write_all(b"<p>Site</p>").unwrap();
        writer
            .add_symlink("image.png", "other.png", options)
            .unwrap();
        writer.finish().unwrap();
        assert_eq!(
            required_space(&archive, 4096, &stop).unwrap_err().code,
            "SITE_INVALID_ARCHIVE"
        );
    }

    #[test]
    fn corrupt_file_fails_streamed_integrity_check() {
        let root = tempfile::tempdir().unwrap();
        let archive = root.path().join("site.zip");
        let destination = root.path().join("files");
        fs::create_dir(&destination).unwrap();
        let html = b"<p>Example content</p>";
        package(&archive, &[("index.html", html)], CompressionMethod::Stored);
        let mut bytes = fs::read(&archive).unwrap();
        let position = bytes
            .windows(html.len())
            .position(|part| part == html)
            .unwrap();
        bytes[position + 3] = b'_';
        fs::write(&archive, bytes).unwrap();
        let unit = fs4::allocation_granularity(&destination).unwrap();
        let stop = CancellationToken::new();
        let reserved = required_space(&archive, unit, &stop).unwrap();
        assert_eq!(
            extract(&archive, &destination, reserved, &stop)
                .unwrap_err()
                .code,
            "SITE_INVALID_ARCHIVE"
        );
    }

    #[test]
    fn cancelled_extraction_leaves_no_files() {
        let root = tempfile::tempdir().unwrap();
        let archive = root.path().join("site.zip");
        let destination = root.path().join("files");
        fs::create_dir(&destination).unwrap();
        package(
            &archive,
            &[("index.html", b"<p>Example content</p>")],
            CompressionMethod::Deflated,
        );
        let stop = CancellationToken::new();
        let unit = fs4::allocation_granularity(&destination).unwrap();
        let reserved = required_space(&archive, unit, &stop).unwrap();
        stop.cancel();
        assert_eq!(
            extract(&archive, &destination, reserved, &stop)
                .unwrap_err()
                .status,
            StatusCode::SERVICE_UNAVAILABLE
        );
        assert!(fs::read_dir(&destination).unwrap().next().is_none());
    }
}
