//! `sharepoint files ls | stat | download | find`

use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::task::{Context, Poll};

use tokio::fs::File;
use tokio::io::{AsyncWrite, AsyncWriteExt as _};

use crate::backend::Backend;
use crate::cli::{FilesCmd, Runtime, TranscriptFormat};
use crate::error::{CliError, Result};
use crate::graph::drives::{Drive, canonical_json};
use crate::graph::sites::Site;
use crate::graph::{children_scope, decode_cursor, encode_cursor, page_cursor, search_scope};
use crate::output::terminal_width;
use crate::reference::{SpecialFileRef, parse, special_file_ref};
use crate::rest::media::MediaRequest;

/// Resolved reference: everything the sub-commands need to call the backend.
struct Resolved {
    site: Site,
    drive: Drive,
    /// Library-relative path of the item the reference names.
    path: String,
}

/// Pagination options shared by list-style commands.
struct PageOpts<'a> {
    limit: usize,
    all: bool,
    page: Option<&'a str>,
    fields: &'a [String],
}

/// Parse `reference`, build auth+client, resolve site and drive.
async fn resolve(rt: &Runtime, reference: &str) -> Result<(Backend, Resolved)> {
    let default_site_set = rt.cfg.default_site.is_some();
    let parsed = parse(reference, default_site_set)?;

    let backend = Backend::from_runtime(rt)?;

    let located = backend
        .locate(
            &parsed,
            &rt.cfg.site_aliases,
            rt.cfg.default_site.as_deref(),
        )
        .await?;

    let drive = located.drive.ok_or_else(|| {
        CliError::Input(format!(
            "reference '{reference}' has no library; use 'Site:Library/path'"
        ))
    })?;

    Ok((
        backend,
        Resolved {
            site: located.site,
            drive,
            path: located.path,
        },
    ))
}

pub async fn run(rt: &Runtime, cmd: FilesCmd) -> Result<()> {
    match cmd {
        FilesCmd::Ls {
            reference,
            recursive,
            limit,
            all,
            page,
            fields,
        } => {
            ls(
                rt,
                &reference,
                recursive,
                limit,
                all,
                page.as_deref(),
                &fields,
            )
            .await
        }

        FilesCmd::Stat { reference } => stat(rt, &reference).await,

        FilesCmd::Download {
            reference,
            path,
            overwrite,
            format,
        } => download(rt, &reference, path.as_deref(), overwrite, format).await,

        FilesCmd::Find {
            reference,
            query,
            name,
            limit,
            all,
            page,
            fields,
        } => {
            find(
                rt,
                &reference,
                query.as_deref(),
                name.as_deref(),
                PageOpts {
                    limit,
                    all,
                    page: page.as_deref(),
                    fields: &fields,
                },
            )
            .await
        }
    }
}

const DEFAULT_LIMIT: usize = 200;

async fn ls(
    rt: &Runtime,
    reference: &str,
    recursive: bool,
    limit: Option<usize>,
    all: bool,
    page: Option<&str>,
    fields: &[String],
) -> Result<()> {
    if recursive && (limit.is_some() || all || page.is_some()) {
        return Err(CliError::Input(
            "`--recursive` cannot be combined with `--limit`/`--all`/`--page`; it always returns the full tree".into(),
        ));
    }

    let (backend, r) = resolve(rt, reference).await?;

    if recursive {
        let items = backend
            .list_children_recursive(&r.site, &r.drive, &r.path)
            .await?;

        if rt.out.json {
            let json_items: Vec<_> = items
                .iter()
                .map(|it| filter_fields(canonical_json(it, &r.site, &r.drive, false), fields))
                .collect();
            rt.out.print_json(&serde_json::json!({
                "total": json_items.len(),
                "next": null,
                "items": json_items,
            }));
        } else {
            let name_w = terminal_width().saturating_sub(40).max(20);
            rt.out.print_data(&format!(
                "{:<name_w$}  {:<6}  {:>10}  {:<16}",
                "NAME", "KIND", "SIZE", "MODIFIED"
            ));
            for it in &items {
                let kind = if it.folder.is_some() {
                    "folder"
                } else {
                    "file"
                };
                let modified = it.modified.as_deref().unwrap_or("");
                let modified_short = modified
                    .replace('T', " ")
                    .chars()
                    .take(16)
                    .collect::<String>();
                rt.out.print_data(&format!(
                    "{:<name_w$}  {:<6}  {:>10}  {:<16}",
                    it.name,
                    kind,
                    display_size(it.size),
                    modified_short
                ));
            }
            rt.out.print_message(&format!("({} item(s))", items.len()));
        }
        return Ok(());
    }

    // Paginated single-level listing.
    let effective_limit = limit.unwrap_or(DEFAULT_LIMIT);
    let scope = children_scope(&r.drive.id, &r.path);
    let (mut current_url, mut skip) = if let Some(token) = page {
        let endpoint = backend.cursor_endpoint().await;
        let cursor = decode_cursor(&endpoint, token, &scope)?;
        (cursor.next, cursor.skip)
    } else {
        (None, 0)
    };

    let mut items: Vec<_> = Vec::new();
    let mut folder_total = None;

    let mut seen = std::collections::HashSet::new();
    let out_cursor = 'outer: loop {
        let pageres = backend
            .list_children(&r.site, &r.drive, &r.path, current_url.as_deref())
            .await?;
        crate::pagination::record_page(&mut seen, &pageres.fetched_url)?;
        folder_total = folder_total.or(pageres.folder_total);

        for (idx, it) in pageres.items.iter().enumerate() {
            if idx < skip {
                continue;
            }
            items.push(it.clone());
            if !all && items.len() >= effective_limit {
                break 'outer page_cursor(
                    &scope,
                    &pageres.fetched_url,
                    pageres.next_url,
                    idx + 1,
                    pageres.items.len(),
                );
            }
        }
        skip = 0;

        match pageres.next_url {
            None => break None,
            Some(url) => current_url = Some(url),
        }
    };

    let next_token = out_cursor.as_ref().map(encode_cursor);
    let total = folder_total.or(crate::pagination::observed_total(
        page.is_some(),
        next_token.is_some(),
        items.len(),
    ));

    if rt.out.json {
        let json_items: Vec<_> = items
            .iter()
            .map(|it| filter_fields(canonical_json(it, &r.site, &r.drive, false), fields))
            .collect();
        rt.out.print_json(&serde_json::json!({
            "total": total,
            "next": next_token,
            "items": json_items,
        }));
    } else {
        let name_w = terminal_width().saturating_sub(40).max(20);
        rt.out.print_data(&format!(
            "{:<name_w$}  {:<6}  {:>10}  {:<16}",
            "NAME", "KIND", "SIZE", "MODIFIED"
        ));
        for it in &items {
            let kind = if it.folder.is_some() {
                "folder"
            } else {
                "file"
            };
            let modified = it.modified.as_deref().unwrap_or("");
            let modified_short = modified
                .replace('T', " ")
                .chars()
                .take(16)
                .collect::<String>();
            rt.out.print_data(&format!(
                "{:<name_w$}  {:<6}  {:>10}  {:<16}",
                it.name,
                kind,
                display_size(it.size),
                modified_short
            ));
        }
        rt.out.print_message(&format!("({} item(s))", items.len()));
    }
    Ok(())
}

async fn stat(rt: &Runtime, reference: &str) -> Result<()> {
    match special_file_ref(reference)? {
        Some(SpecialFileRef::Sharing(url)) => {
            let shared = MediaRequest::for_sharing(rt, &url)?.shared_item().await?;
            rt.out.print_json(&shared.stat(&url));
            return Ok(());
        }
        Some(SpecialFileRef::Transcript(_)) => {
            return Err(CliError::Input(
                "use files download for a Teams transcript URL".into(),
            ));
        }
        None => {}
    }
    let (backend, r) = resolve(rt, reference).await?;
    let item = backend.get_item(&r.site, &r.drive, &r.path).await?;
    let v = canonical_json(&item, &r.site, &r.drive, true);
    // stat is data-heavy: emit canonical JSON in both modes (human readers
    // benefit from the structured form when inspecting metadata).
    rt.out.print_json(&v);
    Ok(())
}

async fn download(
    rt: &Runtime,
    reference: &str,
    output: Option<&str>,
    overwrite: bool,
    format: Option<TranscriptFormat>,
) -> Result<()> {
    let special = special_file_ref(reference)?;
    if format.is_some() && !matches!(special, Some(SpecialFileRef::Transcript(_))) {
        return Err(CliError::Input(
            "--format applies only to a Teams transcript content URL".into(),
        ));
    }
    let source = match special {
        Some(SpecialFileRef::Sharing(url)) => {
            DownloadSource::Shared(MediaRequest::for_sharing(rt, &url)?)
        }
        Some(SpecialFileRef::Transcript(url)) => DownloadSource::Transcript(
            MediaRequest::for_transcript(rt, &url)?,
            format.unwrap_or(TranscriptFormat::Vtt),
        ),
        None => {
            let (backend, resolved) = resolve(rt, reference).await?;
            DownloadSource::Path(backend, resolved)
        }
    };
    let target = match output {
        Some(target) => target.to_owned(),
        None => source.default_filename().await?,
    };

    if output == Some("-") || (target == "-" && matches!(source, DownloadSource::Path(..))) {
        let mut stdout = tokio::io::stdout();
        let bytes = source.write_to(&mut stdout).await?;
        stdout.flush().await.ok();
        rt.out
            .print_message(&format!("{bytes} bytes written to stdout"));
        return Ok(());
    }

    let path = std::path::Path::new(&target);
    let n = save_staged(path, overwrite, None, async |writer| {
        source.write_to(writer).await
    })
    .await?;
    rt.out
        .print_message(&format!("Downloaded {n} byte(s) to {}", path.display()));
    if rt.out.json {
        rt.out.print_json(&serde_json::json!({
            "path": path.display().to_string(),
            "bytes": n,
        }));
    }
    Ok(())
}

enum DownloadSource {
    Path(Backend, Resolved),
    Shared(MediaRequest),
    Transcript(MediaRequest, TranscriptFormat),
}

impl DownloadSource {
    async fn default_filename(&self) -> Result<String> {
        match self {
            Self::Path(_, resolved) => Ok(resolved
                .path
                .rsplit('/')
                .find(|s| !s.is_empty())
                .unwrap_or("download")
                .to_owned()),
            Self::Transcript(_, TranscriptFormat::Vtt) => Ok("transcript.vtt".into()),
            Self::Transcript(_, TranscriptFormat::Json) => Ok("transcript.json".into()),
            Self::Shared(request) => {
                let name = request.shared_item().await?.item.name;
                if matches!(name.as_str(), "" | "." | "..")
                    || name.contains(['/', '\\', ':'])
                    || name.chars().any(char::is_control)
                {
                    return Err(CliError::Protocol(
                        "sharing link returned an unsafe file name; specify --path".into(),
                    ));
                }
                Ok(name)
            }
        }
    }

    async fn write_to(&self, writer: &mut (impl AsyncWrite + Unpin)) -> Result<u64> {
        match self {
            Self::Path(backend, resolved) => {
                backend
                    .download_to_writer(&resolved.site, &resolved.drive, &resolved.path, writer)
                    .await
            }
            Self::Shared(request) => request.shared_download(writer).await,
            Self::Transcript(request, format) => request.transcript(*format, writer).await,
        }
    }
}

/// Download `item_path` from `drive` into the local file `path`.
///
/// The transfer is staged in a temporary file beside the destination and
/// committed only once complete, so a failed or cancelled transfer leaves no
/// partial file, nor a directory created for it. Without `overwrite`, an existing destination (including one
/// created while the transfer ran) is never replaced. `progress`, when given,
/// counts the bytes written so far.
pub(crate) async fn save_download(
    backend: &Backend,
    site: &Site,
    drive: &Drive,
    item_path: &str,
    path: &std::path::Path,
    overwrite: bool,
    progress: Option<Arc<AtomicU64>>,
) -> Result<u64> {
    save_staged(path, overwrite, progress, async |writer| {
        backend
            .download_to_writer(site, drive, item_path, writer)
            .await
    })
    .await
}

async fn save_staged(
    path: &std::path::Path,
    overwrite: bool,
    progress: Option<Arc<AtomicU64>>,
    transfer: impl AsyncFnOnce(&mut CountingWriter<File>) -> Result<u64>,
) -> Result<u64> {
    let target = path.display();
    if path.exists() && !overwrite {
        return Err(CliError::Input(format!(
            "'{target}' already exists; use --overwrite to replace it"
        )));
    }

    // Declared before the staged file so it is dropped after it: a failed or
    // cancelled transfer then also removes the directories it created.
    let mut created = CreatedDirs { dirs: Vec::new() };
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        created.create_all(parent).map_err(|e| {
            CliError::Other(format!("create directory '{}': {e}", parent.display()))
        })?;
    }

    // Stage beside the destination so committing the completed download stays
    // on the same filesystem. Dropping the tempfile cleans up failed transfers.
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| std::path::Path::new("."));
    let staged = tempfile::Builder::new()
        .prefix(".sharepoint-download-")
        .tempfile_in(parent)
        .map_err(|e| CliError::Other(format!("stage download for '{target}': {e}")))?;
    let file = File::from_std(
        staged
            .reopen()
            .map_err(|e| CliError::Other(format!("open staged download: {e}")))?,
    );
    let mut writer = CountingWriter {
        inner: file,
        count: progress,
    };
    let n = transfer(&mut writer).await?;
    writer
        .inner
        .sync_all()
        .await
        .map_err(|e| CliError::Other(format!("sync download: {e}")))?;
    drop(writer);
    // persist_noclobber also protects files created while the transfer ran;
    // an existence check alone would allow a race to overwrite user data.
    let committed = if overwrite {
        staged.persist(path)
    } else {
        staged.persist_noclobber(path)
    };
    committed.map_err(|e| {
        if !overwrite && e.error.kind() == std::io::ErrorKind::AlreadyExists {
            CliError::Input(format!(
                "'{target}' already exists; use --overwrite to replace it"
            ))
        } else {
            CliError::Other(format!("save download to '{target}': {}", e.error))
        }
    })?;
    created.keep();
    Ok(n)
}

/// The directories a download created for its destination, in the order it
/// created them. Unless kept, dropping this removes them again, last first and
/// only while each is empty and still the directory created, so a failed or
/// cancelled transfer leaves no new directory behind and never removes
/// anything else put there meanwhile.
struct CreatedDirs {
    dirs: Vec<(std::path::PathBuf, DirIdentity)>,
}

impl CreatedDirs {
    /// Creates `dir` and any missing parents, recording each directory this
    /// call created and nothing that already existed. Synchronous, so a
    /// cancelled download can never have created a directory it has not
    /// recorded.
    fn create_all(&mut self, dir: &std::path::Path) -> std::io::Result<()> {
        let mut prefix = std::path::PathBuf::new();
        for part in dir.components() {
            prefix.push(part);
            match std::fs::create_dir(&prefix) {
                // One whose identity cannot be read stays: nothing could tell
                // it from a directory put in its place later.
                Ok(()) => {
                    if let Some(identity) = dir_identity(&prefix) {
                        self.dirs.push((prefix.clone(), identity));
                    }
                }
                Err(_) if prefix.is_dir() => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    /// Keeps the directories: the download they were created for completed.
    fn keep(mut self) {
        self.dirs.clear();
    }
}

impl Drop for CreatedDirs {
    fn drop(&mut self) {
        for (dir, identity) in self.dirs.iter().rev() {
            // A directory moved away, and whatever now has its path, stay.
            // Removal fails, leaving it and so its parents, on a directory
            // that is no longer empty.
            if dir_identity(dir).as_ref() == Some(identity) {
                let _ = std::fs::remove_dir(dir);
            }
        }
    }
}

/// What tells one directory from another put at the same path later: the
/// device and inode, or on Windows the volume serial number and file ID.
#[cfg(unix)]
type DirIdentity = (u64, u64);
#[cfg(windows)]
type DirIdentity = (u64, [u8; 16]);

/// The identity of the directory at `path` itself, not of a link's target;
/// `None` when no directory is there or its identity cannot be read.
#[cfg(unix)]
fn dir_identity(path: &std::path::Path) -> Option<DirIdentity> {
    use std::os::unix::fs::MetadataExt;
    let meta = std::fs::symlink_metadata(path)
        .ok()
        .filter(|m| m.is_dir())?;
    Some((meta.dev(), meta.ino()))
}

/// The identity of the directory at `path` itself, not of a link's target;
/// `None` when no directory is there or its identity cannot be read.
#[cfg(windows)]
fn dir_identity(path: &std::path::Path) -> Option<DirIdentity> {
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_INFO,
        FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FileIdInfo,
        GetFileInformationByHandle, GetFileInformationByHandleEx, GetVolumeInformationByHandleW,
    };
    // A directory opens only with backup semantics, and a link as itself
    // only with reparse-point semantics. Reading attributes needs no other
    // access, and sharing everything leaves the entry free to be moved or
    // removed meanwhile.
    let entry = std::fs::OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .ok()?;
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    if unsafe { GetFileInformationByHandle(entry.as_raw_handle(), &mut info) } == 0 {
        return None;
    }
    let attributes = info.dwFileAttributes;
    if attributes & FILE_ATTRIBUTE_DIRECTORY == 0 || attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
    {
        return None;
    }
    // The file ID names the directory itself only where the file system
    // keeps file IDs; on FAT it names a slot in the parent directory, which a
    // replacement can take over.
    let mut file_system = [0u16; 64];
    let read = unsafe {
        GetVolumeInformationByHandleW(
            entry.as_raw_handle(),
            std::ptr::null_mut(),
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            file_system.as_mut_ptr(),
            file_system.len() as u32,
        )
    };
    if read == 0 {
        return None;
    }
    let name_end = file_system.iter().position(|&c| c == 0)?;
    if !matches!(
        String::from_utf16(&file_system[..name_end]).ok()?.as_str(),
        "NTFS" | "ReFS"
    ) {
        return None;
    }
    // The full 128-bit ID: on ReFS the 64-bit file index need not be unique.
    let mut id: FILE_ID_INFO = unsafe { std::mem::zeroed() };
    let read = unsafe {
        GetFileInformationByHandleEx(
            entry.as_raw_handle(),
            FileIdInfo,
            (&raw mut id).cast(),
            size_of::<FILE_ID_INFO>() as u32,
        )
    };
    if read == 0 {
        return None;
    }
    Some((id.VolumeSerialNumber, id.FileId.Identifier))
}

/// Forwards writes to `inner` and adds each accepted byte count to `count`.
struct CountingWriter<W> {
    inner: W,
    count: Option<Arc<AtomicU64>>,
}

impl<W: AsyncWrite + Unpin> AsyncWrite for CountingWriter<W> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        let polled = Pin::new(&mut self.inner).poll_write(cx, buf);
        if let (Poll::Ready(Ok(n)), Some(count)) = (&polled, &self.count) {
            count.fetch_add(*n as u64, Ordering::Relaxed);
        }
        polled
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

async fn find(
    rt: &Runtime,
    reference: &str,
    query: Option<&str>,
    name_glob: Option<&str>,
    opts: PageOpts<'_>,
) -> Result<()> {
    let PageOpts {
        limit,
        all,
        page,
        fields,
    } = opts;
    let (backend, r) = resolve(rt, reference).await?;
    // Permissive default query when only --name is given (Graph requires a query).
    let q = query.unwrap_or("*");
    let scope = search_scope(&r.drive.id, &r.path, q, name_glob);

    // Decode the incoming page token to a (url, skip) cursor.
    let (mut current_url, mut skip) = if let Some(token) = page {
        let endpoint = backend.cursor_endpoint().await;
        let cursor = decode_cursor(&endpoint, token, &scope)?;
        (cursor.next, cursor.skip)
    } else {
        (None, 0)
    };

    let mut items = Vec::new();

    let mut seen = std::collections::HashSet::new();
    let out_cursor = 'outer: loop {
        let res = backend
            .search(&r.drive, &r.path, q, current_url.as_deref())
            .await?;
        crate::pagination::record_page(&mut seen, &res.fetched_url)?;

        for (idx, it) in res.items.iter().enumerate() {
            if idx < skip {
                continue;
            }
            // Apply optional glob filter without counting filtered items toward skip.
            if let Some(g) = name_glob
                && !crate::graph::search::glob_matches(g, &it.name)
            {
                continue;
            }
            items.push(it.clone());
            if !all && items.len() >= limit {
                // Mid-page: note how many raw items from this page we consumed.
                // `skip` is a raw-item index, not a post-filter count. Resume correctness
                // relies on the glob filter being stateless: re-applying it to the same
                // items on the resumed page yields identical filter decisions, so no item
                // is double-emitted or skipped.
                break 'outer page_cursor(
                    &scope,
                    &res.fetched_url,
                    res.next_url,
                    idx + 1,
                    res.items.len(),
                );
            }
        }
        skip = 0;

        // Keep reading until `limit` matches are collected: a page can hold
        // no matches for `--name` while later pages do.
        match res.next_url {
            Some(url) => current_url = Some(url),
            None => break None,
        }
    };

    let next_token = out_cursor.as_ref().map(encode_cursor);
    let total =
        crate::pagination::observed_total(page.is_some(), next_token.is_some(), items.len());
    if rt.out.json {
        let json_items: Vec<_> = items
            .iter()
            .map(|it| filter_fields(canonical_json(it, &r.site, &r.drive, false), fields))
            .collect();
        rt.out.print_json(&serde_json::json!({
            "total": total,
            "next": next_token,
            "items": json_items,
        }));
    } else {
        for it in &items {
            rt.out.print_data(&it.name);
        }
        rt.out
            .print_message(&format!("({} match(es))", items.len()));
    }
    Ok(())
}

/// Filter a JSON object to only include the specified fields.
/// When `fields` is empty, return the object unchanged.
/// A size column cell: the byte count, or `-` when the service reported none.
fn display_size(size: Option<u64>) -> String {
    size.map_or_else(|| "-".to_string(), |bytes| bytes.to_string())
}

fn filter_fields(mut value: serde_json::Value, fields: &[String]) -> serde_json::Value {
    if fields.is_empty() {
        return value;
    }
    if let serde_json::Value::Object(ref mut map) = value {
        map.retain(|k, _| fields.iter().any(|f| f == k));
    }
    value
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn counting_writer_forwards_bytes_and_counts_them() {
        let count = Arc::new(AtomicU64::new(0));
        let mut writer = CountingWriter {
            inner: Vec::new(),
            count: Some(count.clone()),
        };
        writer.write_all(b"hello ").await.unwrap();
        writer.write_all(b"world").await.unwrap();
        writer.flush().await.unwrap();
        assert_eq!(writer.inner, b"hello world");
        assert_eq!(count.load(Ordering::Relaxed), 11);
    }

    /// Dropped unkept, only the directories it created go, and only while
    /// empty; kept, they all stay.
    #[test]
    fn created_dirs_remove_only_what_they_created_while_empty() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("old")).unwrap();
        let dir = root.path().join("old/new/deeper");
        let create = || {
            let mut created = CreatedDirs { dirs: Vec::new() };
            created.create_all(&dir).unwrap();
            assert!(dir.is_dir());
            created
        };

        drop(create());
        assert!(!root.path().join("old/new").exists());
        assert!(root.path().join("old").is_dir());

        let created = create();
        std::fs::write(root.path().join("old/new/other.txt"), b"x").unwrap();
        drop(created);
        assert!(!dir.exists());
        assert!(root.path().join("old/new/other.txt").is_file());
        std::fs::remove_file(root.path().join("old/new/other.txt")).unwrap();

        create().keep();
        assert!(dir.is_dir());
    }

    /// A path that leaves a new directory again (`new/../old`) reaches one
    /// that already existed; only the new one is the download's to remove.
    #[test]
    fn created_dirs_never_remove_a_directory_reached_through_dot_dot() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("old")).unwrap();
        let mut created = CreatedDirs { dirs: Vec::new() };
        created
            .create_all(&root.path().join("new/../old/sub"))
            .unwrap();
        assert!(root.path().join("old/sub").is_dir());
        drop(created);
        assert!(!root.path().join("new").exists());
        assert!(!root.path().join("old/sub").exists());
        assert!(root.path().join("old").is_dir());
    }

    /// A directory moved away during the transfer is no longer at its path;
    /// an empty one put in its place there is not the download's to remove.
    #[test]
    fn created_dirs_leave_a_directory_that_replaced_theirs() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("new");
        let mut created = CreatedDirs { dirs: Vec::new() };
        created.create_all(&dir.join("deeper")).unwrap();
        std::fs::rename(&dir, root.path().join("moved")).unwrap();
        std::fs::create_dir_all(dir.join("deeper")).unwrap();
        // Nothing makes the replacements' creation times differ from the
        // moved directories', so on Windows they are given the same ones.
        #[cfg(windows)]
        for replacement in [dir.clone(), dir.join("deeper")] {
            use std::os::windows::fs::{FileTimesExt, OpenOptionsExt};
            use windows_sys::Win32::Storage::FileSystem::{
                FILE_FLAG_BACKUP_SEMANTICS, FILE_WRITE_ATTRIBUTES,
            };
            let original = root
                .path()
                .join("moved")
                .join(replacement.strip_prefix(&dir).unwrap());
            let original_created = std::fs::metadata(original).unwrap().created().unwrap();
            std::fs::OpenOptions::new()
                .access_mode(FILE_WRITE_ATTRIBUTES)
                .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
                .open(&replacement)
                .unwrap()
                .set_times(std::fs::FileTimes::new().set_created(original_created))
                .unwrap();
            let replaced = std::fs::metadata(&replacement).unwrap().created().unwrap();
            assert_eq!(replaced, original_created);
        }
        drop(created);
        assert!(dir.join("deeper").is_dir());
        assert!(root.path().join("moved/deeper").is_dir());
    }

    /// A file in the way is an error, and what was created before it goes.
    #[test]
    fn created_dirs_stop_at_a_file_in_the_way() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("file"), b"x").unwrap();
        let mut created = CreatedDirs { dirs: Vec::new() };
        assert!(
            created
                .create_all(&root.path().join("new/../file/sub"))
                .is_err()
        );
        drop(created);
        assert!(!root.path().join("new").exists());
        assert!(root.path().join("file").is_file());
    }

    #[tokio::test]
    async fn counting_writer_without_a_counter_still_writes() {
        let mut writer = CountingWriter {
            inner: Vec::new(),
            count: None,
        };
        writer.write_all(b"abc").await.unwrap();
        assert_eq!(writer.inner, b"abc");
    }
}
