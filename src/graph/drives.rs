//! Drive (document library) lookup, item listing, and canonical-shape mapping.

use std::fmt::Write as _;

use serde::Deserialize;

use super::{GraphClient, PagedResponse};
use crate::error::{CliError, Result};

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct Drive {
    pub(crate) id: String,
    pub(crate) name: String,
    #[serde(rename = "driveType", default)]
    pub(crate) drive_type: String,
    /// Server-relative URL of the library root (REST backend only; Graph leaves it `None`).
    #[serde(skip)]
    pub(crate) root_folder: Option<String>,
    /// Browser URL of the library root, as Graph reports it.
    #[serde(rename = "webUrl", default)]
    pub(crate) web_url: Option<String>,
}

impl Drive {
    /// The server-relative path of the library's root folder, decoded and
    /// without a trailing `/`, such as `/sites/Marketing/Shared Documents`:
    /// the library's address, which can differ from its display name.
    /// `None` when the service did not give it.
    pub(crate) fn root_path(&self) -> Option<String> {
        let path = match (&self.root_folder, &self.web_url) {
            (Some(root), _) => root.clone(),
            (None, Some(url)) => {
                let url = url.split(['?', '#']).next().unwrap_or_default();
                crate::reference::percent_decode(url_path(url))
            }
            (None, None) => return None,
        };
        let path = path.trim_end_matches('/');
        (!path.is_empty()).then(|| path.to_string())
    }

    /// The path of the library's root folder below the site at `site_url`,
    /// such as `Shared Documents`, or `Archive/Regional` for a library
    /// rooted deeper: what a URL has between the site and the library's
    /// items. `None` when the service did not give the library's address or
    /// it does not lie below that site.
    pub(crate) fn path_on_site(&self, site_url: &str) -> Option<String> {
        let root = self.root_path()?;
        let site = crate::reference::percent_decode(url_path(site_url.split(['?', '#']).next()?));
        let site = segments(&site);
        let root = segments(&root);
        let below = root.len().checked_sub(site.len()).filter(|&n| n > 0)?;
        let same = site
            .iter()
            .zip(&root)
            .all(|(a, b)| a.to_lowercase() == b.to_lowercase());
        same.then(|| root[root.len() - below..].join("/"))
    }
}

/// The path of a URL, without its scheme and host; a path is its own path.
fn url_path(url: &str) -> &str {
    match url.split_once("://") {
        Some((_, rest)) => rest.find('/').map_or("", |slash| &rest[slash..]),
        None => url,
    }
}

fn segments(path: &str) -> Vec<&str> {
    path.split('/').filter(|s| !s.is_empty()).collect()
}

/// The library on the site at `site_url` whose root folder the leading
/// `segments` of a URL path below that site name, ignoring case, with the
/// number of segments its root takes. The longest root wins, so a library
/// rooted at `Archive/Regional` is matched before one rooted at `Archive`.
pub(crate) fn drive_at_url_path<'a>(
    drives: &'a [Drive],
    site_url: &str,
    path: &[&str],
) -> Option<(&'a Drive, usize)> {
    let path: Vec<String> = path.iter().map(|s| s.to_lowercase()).collect();
    drives
        .iter()
        .filter_map(|drive| {
            let root = drive.path_on_site(site_url)?.to_lowercase();
            let root = segments(&root);
            (root.len() <= path.len() && root.iter().zip(&path).all(|(a, b)| *a == b))
                .then_some((drive, root.len()))
        })
        .max_by_key(|(_, len)| *len)
}

/// Picks the library a name refers to, by title or, failing that, by the
/// last segment of its address, so a URL segment typed as a library name
/// finds the library too. `title_only` leaves the address out, for a name
/// from a URL path whose address the lookup has already matched in full.
/// Both comparisons ignore case.
pub(crate) fn pick_drive(drives: &[Drive], name: &str, title_only: bool) -> Result<Drive> {
    let lower = name.to_lowercase();
    let by_title = drives.iter().find(|d| d.name.to_lowercase() == lower);
    let by_address = || {
        drives.iter().find(|d| {
            d.root_path()
                .and_then(|root| root.rsplit('/').next().map(str::to_lowercase))
                .is_some_and(|last| last == lower)
        })
    };
    let found = if title_only {
        by_title
    } else {
        by_title.or_else(by_address)
    };
    found.cloned().ok_or_else(|| {
        let available = drives
            .iter()
            .map(|d| d.name.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        CliError::NotFound(format!(
            "drive (library) '{name}' not found on this site. Available: {available}"
        ))
    })
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct DriveItem {
    pub(crate) id: String,
    pub(crate) name: String,
    /// `None` when the service did not report a size (a REST folder, a search
    /// result without one).
    #[serde(default)]
    pub(crate) size: Option<u64>,
    #[serde(rename = "eTag", default)]
    pub(crate) etag: Option<String>,
    #[serde(rename = "webUrl", default)]
    pub(crate) web_url: Option<String>,
    #[serde(rename = "createdDateTime", default)]
    pub(crate) created: Option<String>,
    #[serde(rename = "lastModifiedDateTime", default)]
    pub(crate) modified: Option<String>,
    #[serde(rename = "parentReference", default)]
    pub(crate) parent_reference: Option<ParentReference>,
    #[serde(default)]
    pub(crate) folder: Option<Folder>,
    #[serde(default)]
    pub(crate) file: Option<File>,
    /// Present on the top-most item of a drive (the library root), whose
    /// path is `/` whatever its name.
    #[serde(default)]
    pub(crate) root: Option<Root>,
    /// Pre-authenticated short-lived URL — only populated by `/driveItem`
    /// `?select=...&expand=...` when explicitly requested. We never include
    /// it in canonical_json() output unless the caller asks for `stat`.
    #[serde(rename = "@microsoft.graph.downloadUrl", default)]
    pub(crate) download_url: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub(crate) struct ParentReference {
    #[serde(rename = "path", default)]
    pub(crate) path: String,
    /// The drive the parent is in, when Graph reports it.
    #[serde(rename = "driveId", default)]
    pub(crate) drive_id: Option<String>,
}

impl ParentReference {
    /// Whether the parent is known to be in a drive other than `drive_id`,
    /// by the drive id Graph reports or the one in a `/drives/{id}/…` path.
    pub(crate) fn in_other_drive(&self, drive_id: &str) -> bool {
        if self.drive_id.as_deref().is_some_and(|id| id != drive_id) {
            return true;
        }
        self.path
            .strip_prefix("/drives/")
            .and_then(|rest| rest.split(['/', ':']).next())
            .is_some_and(|id| crate::reference::percent_decode(id) != drive_id)
    }
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct Root {}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct Folder {}

#[derive(Debug, Clone, Deserialize, Default)]
pub(crate) struct File {
    #[serde(default)]
    pub(crate) hashes: Hashes,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub(crate) struct Hashes {
    #[serde(rename = "quickXorHash", default)]
    pub(crate) quick_xor: Option<String>,
    #[serde(rename = "sha1Hash", default)]
    pub(crate) sha1: Option<String>,
}

pub(crate) async fn list_drives(graph: &GraphClient, site_id: &str) -> Result<Vec<Drive>> {
    let first_path = format!("/sites/{site_id}/drives");
    graph.page_all(&first_path).await
}

/// Get an item with the `@microsoft.graph.downloadUrl` field populated.
pub(crate) async fn get_item_with_download_url(
    graph: &GraphClient,
    drive_id: &str,
    path: &str,
) -> Result<DriveItem> {
    let api_base = if path.is_empty() || path == "/" {
        format!("/drives/{drive_id}/root")
    } else {
        let trimmed = path.trim_start_matches('/');
        let encoded = encode_path_segments(trimmed);
        format!("/drives/{drive_id}/root:/{encoded}")
    };
    let select = "id,name,size,eTag,webUrl,createdDateTime,lastModifiedDateTime,parentReference,folder,file,root,@microsoft.graph.downloadUrl";
    let api = format!("{api_base}?$select={select}");
    let mut item: DriveItem = graph.get_json(&api).await?;
    if !(path.is_empty() || path == "/") {
        let parent = path
            .trim_end_matches('/')
            .rsplit_once('/')
            .map_or("", |(p, _)| p);
        place_in_folder(&mut item, drive_id, parent);
    }
    Ok(item)
}

/// Record that `item` sits in `folder` when Graph left out its parent path:
/// an item fetched by path, or listed as a folder's child, is known to be
/// there. Without this, `known_full_path` would report its place unknown.
fn place_in_folder(item: &mut DriveItem, drive_id: &str, folder: &str) {
    if known_full_path(item, drive_id).is_some() {
        return;
    }
    let folder = folder.trim_matches('/');
    let path = if folder.is_empty() {
        format!("/drives/{drive_id}/root:")
    } else {
        format!("/drives/{drive_id}/root:/{}", encode_path_segments(folder))
    };
    item.parent_reference = Some(ParentReference {
        path,
        drive_id: Some(drive_id.to_string()),
    });
}

pub(crate) struct ListChildrenResult {
    pub(crate) items: Vec<DriveItem>,
    /// The raw `@odata.nextLink` URL returned by Graph, if there are more items.
    pub(crate) next_url: Option<String>,
    /// The URL that was actually fetched (the `page_url` argument resolved to a
    /// full URL). Used by callers that need to encode a mid-page cursor.
    pub(crate) fetched_url: String,
    /// Number of children in the whole folder, when the backend knows it
    /// regardless of paging.
    pub(crate) folder_total: Option<usize>,
}

/// Fetch one page of children. `page_url` is the full Graph URL to fetch;
/// when `None` the default first-page path is derived from `drive_id` and `path`.
pub(crate) async fn list_children(
    graph: &GraphClient,
    drive_id: &str,
    path: &str,
    page_url: Option<&str>,
) -> Result<ListChildrenResult> {
    let api = match page_url {
        Some(url) => url.to_string(),
        None => {
            if path.is_empty() || path == "/" {
                format!("/drives/{drive_id}/root/children")
            } else {
                let trimmed = path.trim_start_matches('/');
                let encoded = encode_path_segments(trimmed);
                format!("/drives/{drive_id}/root:/{encoded}:/children")
            }
        }
    };
    // Resolve to a full absolute URL so the cursor stored in `fetched_url`
    // is always a complete URL (required by the host-validation check on decode).
    let absolute_url = graph.url(&api).await;
    let mut page: PagedResponse<DriveItem> = graph.get_json(&absolute_url).await?;
    for item in &mut page.value {
        place_in_folder(item, drive_id, path);
    }
    Ok(ListChildrenResult {
        items: page.value,
        next_url: page.next_link,
        fetched_url: absolute_url,
        folder_total: None,
    })
}

pub(crate) async fn list_children_recursive(
    graph: &GraphClient,
    drive_id: &str,
    path: &str,
) -> Result<Vec<DriveItem>> {
    let mut out = Vec::new();
    let mut stack = vec![path.to_string()];
    while let Some(p) = stack.pop() {
        let mut next_url: Option<String> = None;
        let mut seen = std::collections::HashSet::new();
        loop {
            let page = list_children(graph, drive_id, &p, next_url.as_deref()).await?;
            crate::pagination::record_page(&mut seen, &page.fetched_url)?;
            for item in page.items {
                if item.folder.is_some() {
                    let child_path = item_path(&p, &item.name);
                    stack.push(child_path);
                }
                out.push(item);
            }
            next_url = page.next_url;
            if next_url.is_none() {
                break;
            }
        }
    }
    Ok(out)
}

fn item_path(parent: &str, name: &str) -> String {
    if parent.is_empty() || parent == "/" {
        format!("/{name}")
    } else {
        format!("{}/{name}", parent.trim_end_matches('/'))
    }
}

/// Canonical-shape JSON per spec (every list/show command emits this shape).
pub(crate) fn canonical_json(
    item: &DriveItem,
    site: &super::sites::Site,
    drive: &Drive,
    include_download_url: bool,
) -> serde_json::Value {
    item_json(
        item,
        known_full_path(item, &drive.id),
        serde_json::json!({ "id": site.id, "name": site.display_name, "url": site.web_url }),
        serde_json::json!({ "id": drive.id, "name": drive.name }),
        include_download_url,
    )
}

pub(crate) fn item_json(
    item: &DriveItem,
    path: Option<String>,
    site: serde_json::Value,
    drive: serde_json::Value,
    include_download_url: bool,
) -> serde_json::Value {
    let kind = if item.folder.is_some() {
        "folder"
    } else {
        "file"
    };
    let mut hash = serde_json::Map::new();
    if let Some(file) = &item.file {
        if let Some(qx) = &file.hashes.quick_xor {
            hash.insert("quickXor".into(), serde_json::Value::String(qx.clone()));
        }
        if let Some(s) = &file.hashes.sha1 {
            hash.insert("sha1".into(), serde_json::Value::String(s.clone()));
        }
    }

    let mut map = serde_json::Map::new();
    map.insert("id".into(), serde_json::Value::String(item.id.clone()));
    map.insert("name".into(), serde_json::Value::String(item.name.clone()));
    // Some search results carry no parent path, or one in another drive:
    // report the path as unknown rather than placing the item in this one.
    map.insert(
        "path".into(),
        path.map_or(serde_json::Value::Null, serde_json::Value::String),
    );
    map.insert("site".into(), site);
    map.insert("drive".into(), drive);
    map.insert("kind".into(), serde_json::Value::String(kind.into()));
    map.insert("size".into(), serde_json::json!(item.size));
    map.insert("etag".into(), serde_json::json!(item.etag));
    map.insert("created".into(), serde_json::json!(item.created));
    map.insert("modified".into(), serde_json::json!(item.modified));
    map.insert("web_url".into(), serde_json::json!(item.web_url));

    if !hash.is_empty() {
        map.insert("hash".into(), serde_json::Value::Object(hash));
    }
    if include_download_url && let Some(u) = &item.download_url {
        map.insert("download_url".into(), serde_json::Value::String(u.clone()));
    }

    serde_json::Value::Object(map)
}

/// The item's path in the drive `drive_id`, or `None` when its
/// `parentReference` carries no path (as some search results do) or places
/// it in another drive. The drive's root item is at `/`.
///
/// A Graph parent path looks like `/drives/{id}/root:/Folder/Sub%20Dir` and is
/// percent-encoded; the REST backend writes `rest:/Folder/Sub Dir` in plain
/// text, so only the Graph form is decoded.
pub(crate) fn known_full_path(item: &DriveItem, drive_id: &str) -> Option<String> {
    if item.root.is_some() {
        return Some("/".into());
    }
    let parent = item.parent_reference.as_ref()?;
    if parent.in_other_drive(drive_id) {
        return None;
    }
    let (prefix, suffix) = parent.path.split_once(':')?;
    let suffix = suffix.trim_matches('/');
    let suffix = if prefix == "rest" {
        suffix.to_string()
    } else {
        crate::reference::percent_decode(suffix)
    };
    Some(if suffix.is_empty() {
        format!("/{}", item.name)
    } else {
        format!("/{}/{}", suffix, item.name)
    })
}

/// Percent-encodes each path segment using the RFC 3986 unreserved character
/// set, preserving `/` separators so the full path structure is maintained.
pub(crate) fn encode_path_segments(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    let mut first = true;
    for seg in path.split('/') {
        if !first {
            out.push('/');
        }
        first = false;
        for b in seg.bytes() {
            match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                    out.push(b as char)
                }
                _ => write!(out, "%{b:02X}").unwrap(),
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_site() -> super::super::sites::Site {
        super::super::sites::Site {
            id: "S1".into(),
            display_name: "Marketing".into(),
            web_url: "https://contoso.sharepoint.com/sites/Marketing".into(),
        }
    }

    fn fake_drive() -> Drive {
        Drive {
            id: "D1".into(),
            name: "Documents".into(),
            drive_type: "documentLibrary".into(),
            root_folder: None,
            web_url: None,
        }
    }

    #[test]
    fn canonical_includes_hash_when_file() {
        let item = DriveItem {
            id: "I1".into(),
            name: "plan.pptx".into(),
            size: Some(100),
            etag: Some("\"abc\"".into()),
            web_url: Some("https://example".into()),
            created: Some("2025-01-01T00:00:00Z".into()),
            modified: Some("2025-02-01T00:00:00Z".into()),
            parent_reference: Some(ParentReference {
                path: "/drives/D1/root:/Folder".into(),
                drive_id: Some("D1".into()),
            }),
            folder: None,
            file: Some(File {
                hashes: Hashes {
                    quick_xor: Some("QX".into()),
                    sha1: Some("S1".into()),
                },
            }),
            root: None,
            download_url: None,
        };
        let v = canonical_json(&item, &fake_site(), &fake_drive(), false);
        assert_eq!(v["kind"], "file");
        assert_eq!(v["hash"]["quickXor"], "QX");
        assert_eq!(v["hash"]["sha1"], "S1");
        assert_eq!(v["path"], "/Folder/plan.pptx");
        assert!(v.get("download_url").is_none());
    }

    #[test]
    fn canonical_includes_download_url_only_when_requested() {
        let item = DriveItem {
            id: "I1".into(),
            name: "f".into(),
            size: Some(0),
            etag: None,
            web_url: None,
            created: None,
            modified: None,
            parent_reference: None,
            folder: None,
            file: Some(File::default()),
            root: None,
            download_url: Some("https://short-lived".into()),
        };
        let with = canonical_json(&item, &fake_site(), &fake_drive(), true);
        assert_eq!(with["download_url"], "https://short-lived");
        let without = canonical_json(&item, &fake_site(), &fake_drive(), false);
        assert!(without.get("download_url").is_none());
        assert!(without["path"].is_null(), "unknown parent: {without}");
    }

    fn with_parent(name: &str, parent: Option<&str>) -> DriveItem {
        DriveItem {
            id: "I1".into(),
            name: name.into(),
            size: Some(0),
            etag: None,
            web_url: None,
            created: None,
            modified: None,
            parent_reference: parent.map(|path| ParentReference {
                path: path.into(),
                drive_id: None,
            }),
            folder: None,
            file: Some(File::default()),
            root: None,
            download_url: None,
        }
    }

    #[test]
    fn graph_parent_paths_are_percent_decoded() {
        let item = with_parent(
            "deep.docx",
            Some("/drives/D1/root:/Q4%20Plans/50%25%20done"),
        );
        assert_eq!(
            known_full_path(&item, "D1").as_deref(),
            Some("/Q4 Plans/50% done/deep.docx")
        );
    }

    #[test]
    fn rest_parent_paths_are_taken_literally() {
        let item = with_parent("f.txt", Some("rest:/Literal%20Name"));
        assert_eq!(
            known_full_path(&item, "D1").as_deref(),
            Some("/Literal%20Name/f.txt")
        );
    }

    #[test]
    fn root_parents_are_known_and_missing_parents_are_not() {
        assert_eq!(
            known_full_path(&with_parent("x", Some("/drives/D1/root:")), "D1").as_deref(),
            Some("/x")
        );
        assert_eq!(
            known_full_path(&with_parent("x", Some("rest:")), "D1").as_deref(),
            Some("/x")
        );
        assert_eq!(known_full_path(&with_parent("x", None), "D1"), None);
        assert_eq!(known_full_path(&with_parent("x", Some("")), "D1"), None);
    }

    #[test]
    fn a_parent_in_another_drive_leaves_the_path_unknown() {
        let mut item = with_parent("x", Some("/drives/D2/root:/Plans"));
        assert_eq!(known_full_path(&item, "D1"), None);
        assert_eq!(known_full_path(&item, "D2").as_deref(), Some("/Plans/x"));
        // The drive id Graph reports alongside the path decides too.
        item.parent_reference.as_mut().unwrap().drive_id = Some("D2".into());
        assert_eq!(known_full_path(&item, "D1"), None);
        let mut item = with_parent("x", Some("/drive/root:/Plans"));
        assert_eq!(known_full_path(&item, "D1").as_deref(), Some("/Plans/x"));
        item.parent_reference.as_mut().unwrap().drive_id = Some("D2".into());
        assert_eq!(known_full_path(&item, "D1"), None);
    }

    #[test]
    fn the_drive_root_is_at_slash() {
        let item: DriveItem = serde_json::from_value(
            serde_json::json!({"id": "R", "name": "root", "root": {}, "folder": {}}),
        )
        .unwrap();
        assert_eq!(known_full_path(&item, "D1").as_deref(), Some("/"));
    }

    #[test]
    fn a_missing_size_is_unknown_not_zero() {
        let item: DriveItem =
            serde_json::from_value(serde_json::json!({"id": "I", "name": "a.txt", "file": {}}))
                .unwrap();
        let v = canonical_json(&item, &fake_site(), &fake_drive(), false);
        assert!(v["size"].is_null(), "{v}");
        let item: DriveItem = serde_json::from_value(
            serde_json::json!({"id": "I", "name": "e.txt", "size": 0, "file": {}}),
        )
        .unwrap();
        let v = canonical_json(&item, &fake_site(), &fake_drive(), false);
        assert_eq!(v["size"], 0);
    }

    #[test]
    fn item_path_handles_root() {
        assert_eq!(item_path("", "x"), "/x");
        assert_eq!(item_path("/", "x"), "/x");
        assert_eq!(item_path("/A/B", "x"), "/A/B/x");
    }

    #[test]
    fn encode_path_segments_handles_spaces_and_keeps_slashes() {
        assert_eq!(
            encode_path_segments("Marketing Plans/Q1 2025 Deck.pptx"),
            "Marketing%20Plans/Q1%202025%20Deck.pptx"
        );
        assert_eq!(encode_path_segments(""), "");
        assert_eq!(encode_path_segments("a/b/c"), "a/b/c");
    }

    fn graph_drive(id: &str, name: &str, web_url: &str) -> Drive {
        serde_json::from_value(serde_json::json!({"id": id, "name": name, "webUrl": web_url}))
            .unwrap()
    }

    #[test]
    fn a_library_is_found_by_its_title_or_the_last_segment_of_its_address() {
        let site = "https://contoso.sharepoint.com/sites/Marketing";
        let drives = [
            graph_drive("D1", "Documents", &format!("{site}/Shared%20Documents")),
            graph_drive("D2", "Archive", &format!("{site}/Old%20Stuff/?web=1")),
        ];
        let id = |name: &str| pick_drive(&drives, name, false).map(|d| d.id);
        assert_eq!(id("documents").unwrap(), "D1");
        assert_eq!(id("Shared Documents").unwrap(), "D1");
        assert_eq!(id("shared documents").unwrap(), "D1");
        assert_eq!(id("Old Stuff").unwrap(), "D2");
        let err = id("Shared").unwrap_err().to_string();
        assert!(err.contains("Available: Documents, Archive"), "{err}");

        // A name from a URL path whose address was already matched in full
        // can only be a title.
        assert_eq!(pick_drive(&drives, "archive", true).unwrap().id, "D2");
        assert!(pick_drive(&drives, "Old Stuff", true).is_err());

        // A title wins over another library's address.
        let drives = [
            graph_drive("D1", "Documents", &format!("{site}/Reports")),
            graph_drive("D2", "Reports", &format!("{site}/Reports2")),
        ];
        assert_eq!(pick_drive(&drives, "Reports", false).unwrap().id, "D2");
    }

    fn rest_drive(id: &str, name: &str, root: &str) -> Drive {
        Drive {
            id: id.into(),
            name: name.into(),
            drive_type: "documentLibrary".into(),
            root_folder: Some(root.into()),
            web_url: None,
        }
    }

    /// A library's address is the path of its root below the site, from
    /// REST's decoded server-relative root folder or Graph's web URL.
    #[test]
    fn a_library_address_is_its_root_below_the_site() {
        let site = "https://contoso.sharepoint.com/sites/Caf%C3%A9";
        let rest = rest_drive("L1", "Documents", "/sites/Café/Shared Documents/");
        assert_eq!(rest.path_on_site(site).as_deref(), Some("Shared Documents"));
        let deep = graph_drive("D1", "Regional", &format!("{site}/Archive/Regional?web=1"));
        assert_eq!(deep.path_on_site(site).as_deref(), Some("Archive/Regional"));
        assert_eq!(
            deep.path_on_site("http://contoso.sharepoint.com/SITES/CAFÉ/")
                .as_deref(),
            Some("Archive/Regional")
        );
        // Not below this site, or the site itself.
        assert_eq!(
            deep.path_on_site("https://contoso.sharepoint.com/sites/Other"),
            None
        );
        assert_eq!(deep.path_on_site(&format!("{site}/Archive/Regional")), None);
        let root = rest_drive("L2", "Documents", "/Shared Documents");
        assert_eq!(
            root.path_on_site("https://contoso.sharepoint.com")
                .as_deref(),
            Some("Shared Documents")
        );
        let unaddressed = Drive {
            root_folder: None,
            ..rest.clone()
        };
        assert_eq!(unaddressed.root_path(), None);
        assert_eq!(unaddressed.path_on_site(site), None);
    }

    /// A URL path below a site names the library whose whole address its
    /// leading segments are, the longest one first, in any case.
    #[test]
    fn a_url_path_names_the_library_with_the_longest_matching_address() {
        let site = "https://contoso.sharepoint.com/sites/Marketing";
        let drives = [
            rest_drive("L1", "Archive", "/sites/Marketing/Archive"),
            rest_drive("L2", "Regional", "/sites/Marketing/Archive/Regional"),
            rest_drive("L3", "Documents", "/sites/Marketing/Shared Documents"),
        ];
        let at = |path: &[&str]| {
            drive_at_url_path(&drives, site, path).map(|(d, taken)| (d.id.clone(), taken))
        };
        assert_eq!(
            at(&["archive", "regional", "a.txt"]),
            Some(("L2".into(), 2))
        );
        assert_eq!(at(&["Archive", "Other", "a.txt"]), Some(("L1".into(), 1)));
        assert_eq!(at(&["Shared Documents"]), Some(("L3".into(), 1)));
        // The last segment of an address alone is no match, nor a title.
        assert_eq!(at(&["Regional", "Documents"]), None);
        assert_eq!(at(&["Documents"]), None);
    }
}
