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
    /// The library's name as it appears in its URL, which can differ from
    /// its display name: the `Documents` library usually lives at
    /// `/sites/<site>/Shared Documents`.
    pub(crate) fn url_name(&self) -> Option<String> {
        let path = match (&self.root_folder, &self.web_url) {
            (Some(root), _) => root.clone(),
            (None, Some(url)) => {
                let url = url.split(['?', '#']).next().unwrap_or_default();
                crate::reference::percent_decode(url)
            }
            (None, None) => return None,
        };
        path.trim_end_matches('/')
            .rsplit('/')
            .next()
            .filter(|segment| !segment.is_empty())
            .map(str::to_string)
    }
}

/// Picks the library a reference names, by title or by URL segment, so a
/// link copied from the browser finds the library too. `in_url` says the name
/// came from a URL path: the URL segment then wins over another library's
/// title, and otherwise the title wins. Both comparisons ignore case.
pub(crate) fn pick_drive(drives: &[Drive], name: &str, in_url: bool) -> Result<Drive> {
    let lower = name.to_lowercase();
    let by_title = || drives.iter().find(|d| d.name.to_lowercase() == lower);
    let by_url = || {
        drives
            .iter()
            .find(|d| d.url_name().is_some_and(|u| u.to_lowercase() == lower))
    };
    let found = if in_url {
        by_url().or_else(by_title)
    } else {
        by_title().or_else(by_url)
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

pub(crate) async fn find_drive_by_name(
    graph: &GraphClient,
    site_id: &str,
    name: &str,
    in_url: bool,
) -> Result<Drive> {
    pick_drive(&list_drives(graph, site_id).await?, name, in_url)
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
    let kind = if item.folder.is_some() {
        "folder"
    } else {
        "file"
    };
    let path = known_full_path(item, &drive.id);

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
    map.insert(
        "site".into(),
        serde_json::json!({
            "id": site.id,
            "name": site.display_name,
            "url": site.web_url,
        }),
    );
    map.insert(
        "drive".into(),
        serde_json::json!({
            "id": drive.id,
            "name": drive.name,
        }),
    );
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
    fn a_library_is_found_by_its_url_name_as_well_as_its_title() {
        let site = "https://contoso.sharepoint.com/sites/Marketing";
        let drives = [
            graph_drive("D1", "Documents", &format!("{site}/Shared%20Documents")),
            graph_drive("D2", "Archive", &format!("{site}/Old%20Stuff/?web=1")),
        ];
        for in_url in [false, true] {
            let id = |name: &str| pick_drive(&drives, name, in_url).map(|d| d.id);
            assert_eq!(id("documents").unwrap(), "D1");
            assert_eq!(id("Shared Documents").unwrap(), "D1");
            assert_eq!(id("shared documents").unwrap(), "D1");
            assert_eq!(id("Old Stuff").unwrap(), "D2");
            let err = id("Shared").unwrap_err().to_string();
            assert!(err.contains("Available: Documents, Archive"), "{err}");
        }

        // REST reports the server-relative root folder, already decoded.
        let rest = Drive {
            id: "L1".into(),
            name: "Documents".into(),
            drive_type: "documentLibrary".into(),
            root_folder: Some("/sites/Marketing/Shared Documents".into()),
            web_url: None,
        };
        assert_eq!(
            pick_drive(&[rest], "Shared Documents", true).unwrap().id,
            "L1"
        );
    }

    /// When one library's URL segment is another's title, a URL means the
    /// segment and a shorthand reference means the title.
    #[test]
    fn a_url_prefers_the_url_name_and_shorthand_the_title() {
        let site = "https://contoso.sharepoint.com/sites/Marketing";
        let drives = [
            graph_drive("D1", "Documents", &format!("{site}/Reports")),
            graph_drive("D2", "Reports", &format!("{site}/Reports2")),
        ];
        assert_eq!(pick_drive(&drives, "Reports", false).unwrap().id, "D2");
        assert_eq!(pick_drive(&drives, "Reports", true).unwrap().id, "D1");
    }
}
