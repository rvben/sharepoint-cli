//! Reference parsing: turns whatever the user types into a structured
//! `ParsedRef { site, library, path }` without touching the network.
//!
//! Five input forms (tried in order):
//!   1. Full SharePoint URL (incl. `Forms/AllItems.aspx?id=...` or
//!      `?RootFolder=...`, and a library view page, `Forms/<view>.aspx`, for
//!      the library root)
//!   2. `Site:Library/path`
//!   3. `:Library/path` (uses default_site from profile)
//!   4. Bare `Library/path` (only when default_site is set; resolved later)
//!   5. `spo://<site>/<library>/<path>`
//!
//! The parser is intentionally network-free; site/library lookup happens in
//! `Backend::locate` after this returns. A URL's path cannot show where a
//! subsite ends and its library starts, so a URL reference names the site
//! its path starts at (a site under `/sites/`, `/teams/` or `/personal/`, or
//! the tenant root) and the lookup walks the segments after it.

use crate::error::{CliError, Result};

pub(crate) enum SpecialFileRef {
    Sharing(url::Url),
    Transcript(url::Url),
}

/// Recognize links and media subresources before a path-based command can
/// mistake them for a library. Errors never echo the input URL.
pub(crate) fn special_file_ref(raw: &str) -> Result<Option<SpecialFileRef>> {
    let Ok(url) = url::Url::parse(raw.trim()) else {
        return Ok(None);
    };
    classify_file_url(url)
}

fn classify_file_url(url: url::Url) -> Result<Option<SpecialFileRef>> {
    if !matches!(url.scheme(), "http" | "https") {
        return Ok(None);
    }
    let path = url.path();
    let segments: Vec<_> = path.strip_prefix('/').unwrap_or(path).split('/').collect();
    let sharing = percent_decode(segments[0]).starts_with(':');
    let api = segments.iter().enumerate().find_map(|(index, part)| {
        // A deeper web may have its own transcript endpoint. An ordinary
        // library may also contain folders named _api and v2.1.
        let media_route = matches!(
            &segments[index + 1..],
            [
                "v2.1",
                "drives",
                _,
                "items",
                _,
                "versions",
                _,
                "media",
                "transcripts",
                ..
            ]
        );
        let service_path =
            index == 0 || (index == 2 && is_managed_path(segments[0])) || media_route;
        (service_path && percent_decode(part).eq_ignore_ascii_case("_api")).then_some(index)
    });
    if !sharing && api.is_none() {
        return Ok(None);
    }
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
    {
        return Err(CliError::Input(
            "sharing links and transcript URLs must use HTTPS on the configured SharePoint host"
                .into(),
        ));
    }
    if sharing {
        let kind = segments[0].as_bytes();
        if matches!(kind, [b':', letter, b':'] if letter.is_ascii_alphabetic())
            && matches!(segments.as_slice(), [_, "g", rest @ ..] if !rest.is_empty() && rest.iter().all(|part| !part.is_empty()))
        {
            let mut url = url;
            url.set_fragment(None);
            return Ok(Some(SpecialFileRef::Sharing(url)));
        }
        return Err(CliError::Input(
            "unsupported SharePoint sharing link; use a /:type:/g/ link or a direct file URL"
                .into(),
        ));
    }

    let index = api.unwrap();
    if let [
        "_api",
        "v2.1",
        "drives",
        drive,
        "items",
        item,
        "versions",
        "current",
        "media",
        "transcripts",
        track,
        "content",
    ] = &segments[index..]
        && [drive, item, track].into_iter().all(|id| {
            !id.is_empty()
                && percent_decode(id)
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.~!=".contains(&b))
        })
        && segments[..index].iter().all(|part| {
            let decoded = percent_decode(part);
            !decoded.is_empty() && !decoded.contains(['/', '\\', '%', '\0'])
        })
        && url.query().is_none()
        && url.fragment().is_none()
    {
        return Ok(Some(SpecialFileRef::Transcript(url)));
    }
    Err(CliError::Input(
        "unsupported SharePoint API URL; files download accepts the Teams transcript content URL without a query or fragment (--format json selects the JSON form)".into(),
    ))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SiteRef {
    /// `https://contoso.sharepoint.com/sites/Marketing` or OneDrive `*-my.sharepoint.com/personal/...`
    Url(String),
    /// Display name or alias (e.g. `Marketing`); resolved against profile aliases or Graph search.
    Name(String),
    /// Use the `default_site` from config.
    Default,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedRef {
    pub site: SiteRef,
    /// For a URL reference, the first segment after `site`: a library, or a
    /// subsite that `Backend::locate` steps into.
    pub library: Option<String>,
    /// Whether `library` came from a URL path, where it is the library's URL
    /// segment (`Shared Documents`) rather than its title (`Documents`).
    pub library_in_url: bool,
    pub path: String,
    /// Whether a library view page, `Forms/<view>.aspx`, at the end of the
    /// path stands for the library root, as on a URL's own path. A URL's
    /// `id` names the item itself, even a view page.
    pub view_page_is_library: bool,
    /// For a URL with a `RootFolder` query value: the folder it names, which
    /// the reference means when its path is a library view page. Where the
    /// library starts is known only after the lookup, so `Backend::locate`
    /// decides.
    pub view_folder: Option<Box<ParsedRef>>,
}

pub(crate) fn percent_decode(input: &str) -> String {
    // Lightweight percent-decoder — handles `%20` etc. without pulling in another dep.
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(h), Some(l)) = (hex_nibble(bytes[i + 1]), hex_nibble(bytes[i + 2]))
        {
            out.push((h << 4) | l);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

pub(crate) fn split_path_first(s: &str) -> (String, String) {
    let trimmed = s.trim_start_matches('/');
    match trimmed.split_once('/') {
        Some((a, b)) => (a.to_string(), b.to_string()),
        None => (trimmed.to_string(), String::new()),
    }
}

pub(crate) fn normalize_path(p: &str) -> String {
    let mut out = p.trim_matches('/').to_string();
    if out.is_empty() {
        return String::new();
    }
    out.insert(0, '/');
    out
}

/// A library view page, `/Forms/<view>.aspx`: what the browser shows for a
/// library's root when no `id` names a folder. SharePoint reserves `Forms` at
/// the library root for these pages, so no item there has that name. `path`
/// is relative to the library.
pub(crate) fn is_view_page(path: &str) -> bool {
    let mut parts = path.trim_start_matches('/').split('/');
    matches!(
        (parts.next(), parts.next(), parts.next()),
        (Some(forms), Some(page), None) if is_view_page_name(forms, page)
    )
}

fn is_view_page_name(forms: &str, page: &str) -> bool {
    forms.eq_ignore_ascii_case("forms")
        && page.len() > ".aspx".len()
        && page.to_ascii_lowercase().ends_with(".aspx")
}

/// Splits a server-relative path into the site it starts at and the
/// library and path after it. A site under `/sites/`, `/teams/` or
/// `/personal/` (in any case) starts there; any other path starts at the
/// tenant's root site. The first segment after the site is taken as the library: it can
/// also be a subsite, which only the service can tell, so the lookup that
/// resolves the reference walks down from here (`Backend::locate`).
pub(crate) fn is_managed_path(segment: &str) -> bool {
    ["sites", "personal", "teams"]
        .iter()
        .any(|managed| segment.eq_ignore_ascii_case(managed))
}

/// Whether a server-relative path can name a site or something in one. A
/// managed path needs a site name after it; a service path (`/_layouts/`,
/// `/_api/`, `/_vti_bin/`) or a sharing link (`/:w:/r/...`) names no
/// library or subsite, though a library's URL can start with `_`.
fn names_site_content(path: &str) -> bool {
    let mut parts = path.trim_start_matches('/').split('/');
    let first = parts.next().unwrap_or("");
    if is_managed_path(first) {
        parts.next().is_some_and(|name| !name.is_empty())
    } else {
        let service = ["_layouts", "_api", "_vti_bin"]
            .iter()
            .any(|service| first.eq_ignore_ascii_case(service));
        !service && !first.starts_with(':')
    }
}

fn split_server_relative(path: &str) -> (String, Option<String>, String) {
    let trimmed = path.trim_start_matches('/');
    let mut parts = trimmed.splitn(3, '/');
    let kind = parts.next().unwrap_or("");
    let site_name = parts.next().unwrap_or("");
    let (site, rest) = if is_managed_path(kind) && !site_name.is_empty() {
        (format!("/{kind}/{site_name}"), parts.next().unwrap_or(""))
    } else {
        (String::new(), trimmed)
    };
    let (library, path) = split_path_first(rest);
    let library = (!library.is_empty()).then_some(library);
    (site, library, normalize_path(&path))
}

fn parse_url(raw: &str) -> Result<ParsedRef> {
    let parsed = url::Url::parse(raw)
        .map_err(|e| CliError::Input(format!("invalid SharePoint URL: {e}")))?;

    match classify_file_url(parsed.clone())? {
        Some(SpecialFileRef::Sharing(_)) => {
            return Err(CliError::Input(
                "use files stat or files download for SharePoint sharing links".into(),
            ));
        }
        Some(SpecialFileRef::Transcript(_)) => {
            return Err(CliError::Input(
                "use files download for a Teams transcript URL".into(),
            ));
        }
        None => {}
    }

    let host = parsed
        .host_str()
        .ok_or_else(|| CliError::Input("SharePoint URL is missing a host".into()))?;

    if !host.ends_with(".sharepoint.com") {
        return Err(CliError::Input(format!(
            "host '{host}' is not a SharePoint Online host (must end with .sharepoint.com)"
        )));
    }

    let path = percent_decode(parsed.path());

    // Browser copy: `.../sites/<name>/<Library>/Forms/AllItems.aspx?id=<encoded path>`
    // names the item by its server-relative path. A classic library view
    // page names its folder with `?RootFolder=<encoded path>` instead; a
    // valid `id` wins when both are present. Url::query_pairs() already
    // percent-decodes the value once. Decoding again would corrupt
    // user-typed literal percent sequences. A value looks like
    // `/sites/Marketing/Shared Documents/2025/Q4/plan.pptx`; one starting
    // with `//` names another host, not a path on this one.
    let named = |key: &str| {
        parsed
            .query_pairs()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| v.into_owned())
            .filter(|value| {
                value.starts_with('/')
                    && !value.starts_with("//")
                    && !value.trim_matches('/').is_empty()
                    && names_site_content(value)
            })
    };
    let at = |server_relative: &str| {
        let (site, library, path) = split_server_relative(server_relative);
        ParsedRef {
            site: SiteRef::Url(format!("{}://{host}{site}", parsed.scheme())),
            library,
            library_in_url: true,
            path,
            view_page_is_library: false,
            view_folder: None,
        }
    };
    if let Some(id) = named("id") {
        return Ok(at(&id));
    }
    if !names_site_content(&path) {
        return Err(CliError::Input(
            "URL does not look like a SharePoint site reference; use a direct SharePoint URL, Site:Library/path, :Library/path, Library/path with a default site, or spo://Site/Library/path".into(),
        ));
    }
    // Plain path form: `https://<host>/sites/<name>/<Library>/<path>`, where
    // a view page of the library, `<Library>/Forms/<view>.aspx`, names the
    // library root, or the folder its `RootFolder` names, once the lookup
    // has placed the library. On any other URL `RootFolder` is not the
    // target.
    Ok(ParsedRef {
        view_page_is_library: true,
        view_folder: named("RootFolder").map(|folder| Box::new(at(&folder))),
        ..at(&path)
    })
}

fn parse_spo_uri(raw: &str) -> Result<ParsedRef> {
    let stripped = raw
        .strip_prefix("spo://")
        .ok_or_else(|| CliError::Input(format!("not an spo:// URI: {raw}")))?;
    let mut parts = stripped.splitn(3, '/');
    let site = parts
        .next()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| CliError::Input(format!("spo:// missing site segment: {raw}")))?;
    let library = parts.next().filter(|s| !s.is_empty()).map(str::to_string);
    let path = parts.next().unwrap_or("");
    Ok(ParsedRef {
        site: SiteRef::Name(percent_decode(site)),
        library: library.map(|s| percent_decode(&s)),
        library_in_url: false,
        path: normalize_path(&percent_decode(path)),
        view_page_is_library: false,
        view_folder: None,
    })
}

/// Parse a reference string. `default_site_set` lets the parser distinguish
/// the bare `Library/path` form from an unrelated identifier.
pub fn parse(raw: &str, default_site_set: bool) -> Result<ParsedRef> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err(CliError::Input("empty reference".into()));
    }

    if raw.starts_with("spo://") {
        return parse_spo_uri(raw);
    }
    if raw.split_once("://").is_some_and(|(scheme, _)| {
        scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http")
    }) {
        return parse_url(raw);
    }

    // `:Library/path` — default-site form
    if let Some(rest) = raw.strip_prefix(':') {
        let (library, path) = split_path_first(rest);
        if library.is_empty() {
            return Err(CliError::Input(
                "':Library/path' form needs a library name after the colon".into(),
            ));
        }
        return Ok(ParsedRef {
            site: SiteRef::Default,
            library: Some(percent_decode(&library)),
            library_in_url: false,
            path: normalize_path(&percent_decode(&path)),
            view_page_is_library: false,
            view_folder: None,
        });
    }

    // `Site:Library/path` — note: must occur BEFORE `Library/path` so colons take priority.
    if let Some((site, rest)) = raw.split_once(':')
        && !site.is_empty()
        && !rest.is_empty()
    {
        let (library, path) = split_path_first(rest);
        if library.is_empty() {
            return Err(CliError::Input(format!("'{raw}' has no library after ':'")));
        }
        return Ok(ParsedRef {
            site: SiteRef::Name(percent_decode(site)),
            library: Some(percent_decode(&library)),
            library_in_url: false,
            path: normalize_path(&percent_decode(&path)),
            view_page_is_library: false,
            view_folder: None,
        });
    }

    // Bare `Library/path` — only when default_site is configured.
    if default_site_set {
        let (library, path) = split_path_first(raw);
        if library.is_empty() {
            return Err(CliError::Input(format!("could not parse reference: {raw}")));
        }
        return Ok(ParsedRef {
            site: SiteRef::Default,
            library: Some(percent_decode(&library)),
            library_in_url: false,
            path: normalize_path(&percent_decode(&path)),
            view_page_is_library: false,
            view_folder: None,
        });
    }

    Err(CliError::Input(format!(
        "ambiguous reference '{raw}': set a default_site or use 'Site:Library/path'"
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_full_https_url() {
        let r = parse(
            "https://contoso.sharepoint.com/sites/Marketing/Shared Documents/2025/Q4.pptx",
            false,
        )
        .unwrap();
        assert!(matches!(r.site, SiteRef::Url(_)));
        assert_eq!(r.library.as_deref(), Some("Shared Documents"));
        assert!(r.library_in_url);
        assert_eq!(r.path, "/2025/Q4.pptx");
    }

    #[test]
    fn parses_browser_form_with_id_query() {
        let r = parse(
            "https://contoso.sharepoint.com/sites/Marketing/Shared%20Documents/Forms/AllItems.aspx?id=%2Fsites%2FMarketing%2FShared%20Documents%2F2025%2FQ4%2Eplan%2Epptx&p=1",
            false,
        )
        .unwrap();
        assert_eq!(r.library.as_deref(), Some("Shared Documents"));
        assert_eq!(r.path, "/2025/Q4.plan.pptx");
    }

    /// A classic library view names its folder with `RootFolder`, which the
    /// reference means only once the lookup has confirmed the URL's path is
    /// a library's view page, so the parser keeps both; `id`, the newer key,
    /// names the item outright and wins when a link carries both.
    #[test]
    fn a_classic_view_url_carries_the_folder_its_root_folder_names() {
        let marketing = SiteRef::Url("https://contoso.sharepoint.com/sites/Marketing".into());
        let view =
            "https://contoso.sharepoint.com/sites/Marketing/Shared%20Documents/Forms/AllItems.aspx";
        let plans = "%2Fsites%2FMarketing%2FShared%20Documents%2FPlans";
        for query in [
            format!("RootFolder={plans}&FolderCTID=0x0120"),
            format!("rootfolder={plans}"),
            // An `id` that names no path leaves `RootFolder` to name the folder.
            format!("id=&RootFolder={plans}"),
            format!("id=garbage&RootFolder={plans}"),
            format!("id=%2F%2Fexample.test%2Fbogus&RootFolder={plans}"),
            // Nor does one that names no site content.
            format!("id=%2Fsites&RootFolder={plans}"),
            format!("id=%2F_layouts%2F15%2Fx.aspx&RootFolder={plans}"),
            format!("id=%2F%3Aw%3A%2Fr%2Fa.docx&RootFolder={plans}"),
        ] {
            let r = parse(&format!("{view}?{query}"), false).unwrap();
            assert_eq!(r.site, marketing, "{query}");
            assert_eq!(r.library.as_deref(), Some("Shared Documents"), "{query}");
            assert_eq!(r.path, "/Forms/AllItems.aspx", "{query}");
            let folder = r.view_folder.expect(&query);
            assert_eq!(folder.site, marketing, "{query}");
            assert_eq!(
                folder.library.as_deref(),
                Some("Shared Documents"),
                "{query}"
            );
            assert_eq!(folder.path, "/Plans", "{query}");
            assert!(
                folder.library_in_url && folder.view_folder.is_none(),
                "{query}"
            );
        }
        for (query, path) in [
            (format!("ID={plans}"), "/Plans"),
            (
                format!("RootFolder={plans}&id={plans}%2Fq1.txt"),
                "/Plans/q1.txt",
            ),
        ] {
            let r = parse(&format!("{view}?{query}"), false).unwrap();
            assert_eq!(r.library.as_deref(), Some("Shared Documents"), "{query}");
            assert_eq!(r.path, path, "{query}");
            assert_eq!(r.view_folder, None, "{query}");
        }
        // The URL's own path stays the reference's path on any URL.
        for (url, path) in [
            ("Shared%20Documents/file.bin", "/file.bin"),
            (
                "Shared%20Documents/Archive/Forms/AllItems.aspx",
                "/Archive/Forms/AllItems.aspx",
            ),
            ("Shared%20Documents", ""),
        ] {
            let raw =
                format!("https://contoso.sharepoint.com/sites/Marketing/{url}?RootFolder={plans}");
            assert_eq!(parse(&raw, false).unwrap().path, path, "{url}");
        }
        // A `RootFolder` that names no path on this host is no folder.
        for value in [
            "garbage",
            "%2F%2Fexample.test%2FPlans",
            "%2F",
            "%2Fsites%2F",
            "%2F_layouts%2F15",
        ] {
            let r = parse(&format!("{view}?RootFolder={value}"), false).unwrap();
            assert_eq!(r.view_folder, None, "{value}");
        }
    }

    #[test]
    fn parses_onedrive_personal_url() {
        let r = parse(
            "https://contoso-my.sharepoint.com/personal/alice_contoso_com/Documents/file.txt",
            false,
        )
        .unwrap();
        match r.site {
            SiteRef::Url(u) => assert!(u.contains("/personal/alice_contoso_com")),
            _ => panic!("expected URL site"),
        }
        assert_eq!(r.library.as_deref(), Some("Documents"));
    }

    #[test]
    fn rejects_non_sharepoint_url() {
        assert!(parse("https://example.com/x", false).is_err());
    }

    #[test]
    fn a_tenant_root_url_names_the_root_site() {
        for raw in [
            "https://contoso.sharepoint.com",
            "https://contoso.sharepoint.com/",
            "https://contoso.sharepoint.com//",
        ] {
            let r = parse(raw, false).unwrap();
            assert_eq!(
                r.site,
                SiteRef::Url("https://contoso.sharepoint.com".into()),
                "{raw}"
            );
            assert_eq!(r.library, None, "{raw}");
            assert_eq!(r.path, "", "{raw}");
        }
        // A path outside `/sites/`, `/teams/` and `/personal/` starts at the
        // root site: a library there, or a subsite the lookup steps into.
        let r = parse(
            "https://contoso.sharepoint.com/Shared%20Documents/a%20b.txt",
            false,
        )
        .unwrap();
        assert_eq!(
            r.site,
            SiteRef::Url("https://contoso.sharepoint.com".into())
        );
        assert_eq!(r.library.as_deref(), Some("Shared Documents"));
        assert!(r.library_in_url);
        assert_eq!(r.path, "/a b.txt");
    }

    /// Service pages, sharing links and a managed path with no site name
    /// name no site content, so they are refused before any lookup.
    #[test]
    fn a_url_that_names_no_site_content_is_refused() {
        for raw in [
            "https://contoso.sharepoint.com/_layouts/15/Doc.aspx?sourcedoc=x",
            "https://contoso.sharepoint.com/_api/web",
            "https://contoso.sharepoint.com/_LAYOUTS/15/start.aspx",
            "https://contoso.sharepoint.com/_vti_bin/client.svc",
            "https://contoso.sharepoint.com/:w:/r/sites/Marketing/Shared%20Documents/a.docx",
            "https://contoso.sharepoint.com/sites",
            "https://contoso.sharepoint.com/sites/",
            "https://contoso.sharepoint.com/Teams//Shared%20Documents",
        ] {
            let err = parse(raw, false).unwrap_err();
            assert!(matches!(err, CliError::Input(_)), "{raw}: {err:?}");
        }
        // The service page a browser copy points at still works through
        // its `id`.
        let r = parse(
            "https://contoso.sharepoint.com/_layouts/15/x.aspx?id=%2Fsites%2FMarketing%2FShared%20Documents%2Fa.docx",
            false,
        )
        .unwrap();
        assert_eq!(r.library.as_deref(), Some("Shared Documents"));
        assert_eq!(r.path, "/a.docx");
        // A library's URL can start with `_` all the same.
        let r = parse("https://contoso.sharepoint.com/_Archive/a.txt", false).unwrap();
        assert_eq!(r.library.as_deref(), Some("_Archive"));
        assert_eq!(r.path, "/a.txt");
    }

    /// The parser cannot tell a subsite from a library, so a URL names the
    /// site its path starts at and the segments after it, which the lookup
    /// walks; the `id` of a link copied in a subsite starts at the same site.
    #[test]
    fn a_subsite_url_starts_at_the_site_its_path_starts_at() {
        let marketing = SiteRef::Url("https://contoso.sharepoint.com/sites/Marketing".into());
        for raw in [
            "https://contoso.sharepoint.com/sites/Marketing/Regional/Shared%20Documents/Plans/q1.txt",
            "https://contoso.sharepoint.com/sites/Marketing/Regional/Shared%20Documents/Forms/AllItems.aspx?id=%2Fsites%2FMarketing%2FRegional%2FShared%20Documents%2FPlans%2Fq1.txt",
        ] {
            let r = parse(raw, false).unwrap();
            assert_eq!(r.site, marketing, "{raw}");
            assert_eq!(r.library.as_deref(), Some("Regional"), "{raw}");
            assert_eq!(r.path, "/Shared Documents/Plans/q1.txt", "{raw}");
        }
        // `RootFolder` on a view page of a subsite's library starts there too.
        let r = parse(
            "https://contoso.sharepoint.com/sites/Marketing/Regional/Shared%20Documents/Forms/AllItems.aspx?RootFolder=%2Fsites%2FMarketing%2FRegional%2FShared%20Documents%2FPlans",
            false,
        )
        .unwrap();
        assert_eq!(r.site, marketing);
        assert_eq!(r.library.as_deref(), Some("Regional"));
        assert_eq!(r.path, "/Shared Documents/Forms/AllItems.aspx");
        let folder = r.view_folder.unwrap();
        assert_eq!(folder.site, marketing);
        assert_eq!(folder.library.as_deref(), Some("Regional"));
        assert_eq!(folder.path, "/Shared Documents/Plans");
        // Managed paths match in any case, as SharePoint's do; the URL keeps
        // its spelling.
        for kind in ["Sites", "TEAMS", "Personal"] {
            let r = parse(
                &format!("https://contoso.sharepoint.com/{kind}/Marketing/Regional/Lib/a.txt"),
                false,
            )
            .unwrap();
            assert_eq!(
                r.site,
                SiteRef::Url(format!("https://contoso.sharepoint.com/{kind}/Marketing")),
                "{kind}"
            );
            assert_eq!(r.library.as_deref(), Some("Regional"), "{kind}");
            assert_eq!(r.path, "/Lib/a.txt", "{kind}");
        }
    }

    /// A library's view page without an `id` keeps its path, which shows the
    /// library root once the lookup has placed the library
    /// (`Backend::locate`); `is_view_page` is how it tells.
    #[test]
    fn a_library_view_url_keeps_the_view_page_for_the_lookup() {
        for view in [
            "Forms/AllItems.aspx?viewid=%7B1234%7D",
            "Forms/AllItems.aspx",
            "forms/MyView.ASPX?viewpath=x",
        ] {
            let raw =
                format!("https://contoso.sharepoint.com/sites/Marketing/Shared%20Documents/{view}");
            let r = parse(&raw, false).unwrap();
            assert_eq!(
                r.site,
                SiteRef::Url("https://contoso.sharepoint.com/sites/Marketing".into()),
                "{view}"
            );
            assert_eq!(r.library.as_deref(), Some("Shared Documents"), "{view}");
            assert!(is_view_page(&r.path), "{view}: {}", r.path);
            assert!(r.library_in_url);
        }
        // Anything else under the library is an item path as before.
        for (tail, path) in [
            ("Forms/Sub/AllItems.aspx", "/Forms/Sub/AllItems.aspx"),
            ("Forms/AllItems.aspx/more", "/Forms/AllItems.aspx/more"),
            ("Reports/AllItems.aspx", "/Reports/AllItems.aspx"),
            ("Forms/.aspx", "/Forms/.aspx"),
            ("Forms", "/Forms"),
        ] {
            let raw =
                format!("https://contoso.sharepoint.com/sites/Marketing/Shared%20Documents/{tail}");
            assert_eq!(parse(&raw, false).unwrap().path, path, "{tail}");
            assert!(!is_view_page(path), "{tail}");
        }
    }

    #[test]
    fn parses_site_colon_library_path_form() {
        let r = parse("Marketing:Shared Documents/2025/plan.pptx", false).unwrap();
        assert_eq!(r.site, SiteRef::Name("Marketing".into()));
        assert_eq!(r.library.as_deref(), Some("Shared Documents"));
        assert!(!r.library_in_url);
        assert_eq!(r.path, "/2025/plan.pptx");
    }

    #[test]
    fn parses_default_site_colon_form() {
        let r = parse(":Documents/file.txt", false).unwrap();
        assert_eq!(r.site, SiteRef::Default);
        assert_eq!(r.library.as_deref(), Some("Documents"));
        assert_eq!(r.path, "/file.txt");
    }

    #[test]
    fn bare_library_path_requires_default_site() {
        assert!(parse("Documents/file.txt", false).is_err());
        let r = parse("Documents/file.txt", true).unwrap();
        assert_eq!(r.site, SiteRef::Default);
        assert_eq!(r.library.as_deref(), Some("Documents"));
        assert_eq!(r.path, "/file.txt");
    }

    #[test]
    fn parses_spo_uri() {
        let r = parse("spo://Marketing/Shared%20Documents/2025/plan.pptx", false).unwrap();
        assert_eq!(r.site, SiteRef::Name("Marketing".into()));
        assert_eq!(r.library.as_deref(), Some("Shared Documents"));
        assert_eq!(r.path, "/2025/plan.pptx");
    }

    #[test]
    fn empty_reference_errors() {
        assert!(parse("", false).is_err());
        assert!(parse("   ", false).is_err());
    }

    #[test]
    fn library_only_path_normalizes_to_root() {
        let r = parse(":Documents", false).unwrap();
        assert_eq!(r.path, "");
    }

    #[test]
    fn percent_escapes_in_colon_form_path_are_decoded() {
        let r = parse(":Documents/Hello%20World.txt", false).unwrap();
        assert_eq!(r.path, "/Hello World.txt");
    }

    #[test]
    fn parses_id_query_with_literal_percent() {
        // `Url::query_pairs()` decodes exactly one layer of percent-encoding. When
        // the source contains double-encoded sequences (e.g. SharePoint encodes a
        // space as `%20`, then a transport layer encodes the `%` to `%25`,
        // producing `%2520`), one decode pass yields `%20` — which is part of
        // SharePoint's own path and must NOT be decoded again.
        let r = parse(
            "https://contoso.sharepoint.com/sites/Marketing/Forms/AllItems.aspx?id=%2Fsites%2FMarketing%2FShared%2520Documents%2Ffile%2520name.pptx",
            false,
        )
        .unwrap();
        assert_eq!(
            r.site,
            SiteRef::Url("https://contoso.sharepoint.com/sites/Marketing".into())
        );
        assert_eq!(r.library.as_deref(), Some("Shared%20Documents"));
        assert_eq!(r.path, "/file%20name.pptx");
    }

    #[test]
    fn site_colon_library_decodes_percent_escapes() {
        let r = parse("My%20Site:My%20Library/foo.txt", false).unwrap();
        assert_eq!(r.site, SiteRef::Name("My Site".into()));
        assert_eq!(r.library.as_deref(), Some("My Library"));
        assert_eq!(r.path, "/foo.txt");
    }

    #[test]
    fn default_site_colon_form_decodes_percent_escapes() {
        let r = parse(":My%20Library/foo%20bar.txt", false).unwrap();
        assert_eq!(r.site, SiteRef::Default);
        assert_eq!(r.library.as_deref(), Some("My Library"));
        assert_eq!(r.path, "/foo bar.txt");
    }

    #[test]
    fn bare_library_path_decodes_percent_escapes() {
        let r = parse("My%20Library/foo%20bar.txt", true).unwrap();
        assert_eq!(r.site, SiteRef::Default);
        assert_eq!(r.library.as_deref(), Some("My Library"));
        assert_eq!(r.path, "/foo bar.txt");
    }
}
