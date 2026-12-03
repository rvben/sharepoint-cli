//! Backend dispatch: one enum the commands talk to, implemented by either
//! Microsoft Graph or SharePoint REST. Both return the same domain types.

use std::collections::BTreeMap;

use tokio::io::AsyncWrite;

use crate::auth::AuthContext;
use crate::cli::Runtime;
use crate::config::BackendKind;
use crate::error::{CliError, Result};
use crate::graph::drives::{
    Drive, DriveItem, ListChildrenResult, drive_at_url_path, encode_path_segments, pick_drive,
};
use crate::graph::search::SearchResult;
use crate::graph::sites::{Site, SiteListResult};
use crate::graph::{self, GraphClient};
use crate::reference::{
    ParsedRef, SiteRef, is_view_page, normalize_path, percent_decode, split_path_first,
};
use crate::rest::{self, RestClient};

/// Where a reference leads: a site, and a library and path in it when the
/// reference names one.
pub(crate) struct Located {
    pub(crate) site: Site,
    pub(crate) drive: Option<Drive>,
    /// Library-relative, `""` for the library root.
    pub(crate) path: String,
}

/// The library and path below a subsite that `path`, relative to the
/// subsite, names.
fn descend(path: &str) -> (Option<String>, String) {
    let (next, rest) = split_path_first(path);
    ((!next.is_empty()).then_some(next), normalize_path(&rest))
}

/// Whether two site URLs name the same site: compared decoded, in any case,
/// without a trailing `/` and without the scheme, since the service answers
/// with `https` whatever a reference used.
fn same_site_url(a: &str, b: &str) -> bool {
    let key = |url: &str| {
        let url = percent_decode(url).to_lowercase();
        let url = url.split_once("://").map_or(url.as_str(), |(_, rest)| rest);
        url.trim_end_matches('/').to_string()
    };
    key(a) == key(b)
}

fn subsite_url(parent_url: &str, segment: &str) -> String {
    format!(
        "{}/{}",
        parent_url.trim_end_matches('/'),
        encode_path_segments(segment)
    )
}

/// The path, relative to `located`'s library, of `folder` when it lies in
/// that library: on the same host, below the library's root folder,
/// compared in any case. `None` when it does not, or the library's address
/// is unknown.
fn path_in_library(located: &Located, folder: &ParsedRef) -> Option<String> {
    let SiteRef::Url(folder_site) = &folder.site else {
        return None;
    };
    let host = |url: &str| {
        let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
        rest.split('/').next().unwrap_or_default().to_lowercase()
    };
    let root = located.drive.as_ref()?.root_path()?.to_lowercase();
    let root: Vec<&str> = root.split('/').filter(|s| !s.is_empty()).collect();
    let site_path = folder_site
        .split_once("://")
        .and_then(|(_, rest)| rest.find('/').map(|slash| &rest[slash..]))
        .unwrap_or_default();
    let folder: Vec<&str> = site_path
        .split('/')
        .chain(folder.library.as_deref())
        .chain(folder.path.split('/'))
        .filter(|s| !s.is_empty())
        .collect();
    (host(folder_site) == host(&located.site.web_url)
        && folder.len() >= root.len()
        && root
            .iter()
            .zip(&folder)
            .all(|(a, b)| *a == b.to_lowercase()))
    .then(|| normalize_path(&folder[root.len()..].join("/")))
}

/// The library among `drives` rooted deeper inside `located`'s library that
/// `path`, relative to that library, leads into, and the path relative to
/// it: the library a direct link to the same folder names. `None` when
/// none is, or the library's address is unknown.
fn drive_in_library<'a>(
    drives: &'a [Drive],
    located: &Located,
    path: &str,
) -> Option<(&'a Drive, String)> {
    let site = &located.site.web_url;
    let address = located.drive.as_ref()?.path_on_site(site)?;
    let segments: Vec<&str> = address
        .split('/')
        .chain(path.split('/'))
        .filter(|s| !s.is_empty())
        .collect();
    let (drive, taken) = drive_at_url_path(drives, site, &segments)?;
    Some((drive, normalize_path(&segments[taken..].join("/"))))
}

pub(crate) enum Backend {
    Graph(GraphClient),
    Rest(RestClient),
}

impl Backend {
    pub(crate) fn from_runtime(rt: &Runtime) -> Result<Self> {
        Ok(match rt.cfg.backend {
            BackendKind::Graph => Backend::Graph(GraphClient::new(AuthContext::new(
                rt.cfg.clone(),
                rt.cache_path.clone(),
            ))),
            BackendKind::Rest => Backend::Rest(RestClient::from_config(&rt.cfg, &rt.session_path)?),
        })
    }

    /// Base URL page tokens must point at.
    pub(crate) async fn cursor_endpoint(&self) -> String {
        match self {
            Backend::Graph(g) => g.graph_endpoint().await,
            Backend::Rest(r) => r.endpoint().to_string(),
        }
    }

    pub(crate) async fn list_sites(
        &self,
        query: Option<&str>,
        page_url: Option<&str>,
    ) -> Result<SiteListResult> {
        match self {
            Backend::Graph(g) => graph::sites::list(g, query, page_url).await,
            Backend::Rest(r) => rest::sites::list(r, query, page_url).await,
        }
    }

    pub(crate) async fn resolve_site(
        &self,
        site_ref: &SiteRef,
        aliases: &BTreeMap<String, String>,
        default_site: Option<&str>,
    ) -> Result<Site> {
        match self {
            Backend::Graph(g) => graph::sites::resolve(g, site_ref, aliases, default_site).await,
            Backend::Rest(r) => rest::sites::resolve(r, site_ref, aliases, default_site).await,
        }
    }

    pub(crate) async fn list_drives(&self, site: &Site) -> Result<Vec<Drive>> {
        match self {
            Backend::Graph(g) => graph::drives::list_drives(g, &site.id).await,
            Backend::Rest(r) => rest::drives::list_drives(r, site).await,
        }
    }

    /// The site, library and library-relative path a parsed reference names.
    ///
    /// A URL reference's path shows where its site starts but not where a
    /// subsite ends: after `/sites/Marketing`, `Regional/Shared Documents`
    /// is a library on the subsite `Regional`. So the segments are matched
    /// first against the address of each library on the site reached so
    /// far, which can take more than one segment (`Archive/Regional`), and
    /// otherwise the next segment is a subsite to step into. SharePoint
    /// gives a library and a subsite of one site different URLs, so at most
    /// one of them matches. A subsite the service does not show can have one
    /// below it that it does, so the next segments together are tried as a
    /// subsite too. A library title is the last resort, for a hand-typed
    /// URL, once no subsite on the URL's path answers. A library's
    /// view page in a URL shows the library root, or the folder the URL's
    /// `RootFolder` names.
    pub(crate) async fn locate(
        &self,
        parsed: &ParsedRef,
        aliases: &BTreeMap<String, String>,
        default_site: Option<&str>,
    ) -> Result<Located> {
        // Until the lookup has placed the library, a path ending in
        // `Forms/<view>.aspx` can as well be an ordinary item, so a failed
        // lookup is reported, never redirected to `RootFolder`.
        let (located, drives) = self.walk(parsed, aliases, default_site).await?;
        if !(parsed.view_page_is_library && located.drive.is_some() && is_view_page(&located.path))
        {
            return Ok(located);
        }
        let Some(folder) = &parsed.view_folder else {
            return Ok(Located {
                path: String::new(),
                ..located
            });
        };
        // A library rooted deeper inside the viewed library's address takes
        // a folder there, as it does in a direct link to the folder.
        match path_in_library(&located, folder) {
            Some(path) => Ok(match drive_in_library(&drives, &located, &path) {
                Some((drive, path)) => Located {
                    drive: Some(drive.clone()),
                    path,
                    ..located
                },
                None => Located { path, ..located },
            }),
            None => Ok(self.walk(folder, aliases, default_site).await?.0),
        }
    }

    /// Walks a reference's segments from its site, as `locate` describes,
    /// and returns where they lead with the libraries of the site reached,
    /// when it lists them. A subsite the service denies is stepped into even
    /// when a library on the site above has its name as title: the URL's
    /// path comes first, and guessing the library instead could list a
    /// different location.
    async fn walk(
        &self,
        parsed: &ParsedRef,
        aliases: &BTreeMap<String, String>,
        default_site: Option<&str>,
    ) -> Result<(Located, Vec<Drive>)> {
        // For a URL reference, the URL of the site reached so far, below
        // which the walk looks for subsites.
        let mut url = match &parsed.site {
            SiteRef::Url(url) if parsed.library_in_url => Some(url.clone()),
            _ => None,
        };
        // The service can answer a URL with a site above it, which the URL
        // does not name: that is no site at the URL.
        let mut site = match (
            self.resolve_site(&parsed.site, aliases, default_site).await,
            &parsed.site,
        ) {
            (Ok(site), SiteRef::Url(asked)) if !same_site_url(&site.web_url, asked) => {
                Err(CliError::NotFound(format!(
                    "no site at {asked}: the service answered with {}",
                    site.web_url
                )))
            }
            (site, _) => site,
        };
        let mut library = parsed.library.clone();
        let mut path = parsed.path.clone();
        loop {
            let Some(name) = library else {
                let located = Located {
                    site: site?,
                    drive: None,
                    path: String::new(),
                };
                return Ok((located, Vec::new()));
            };
            // The segments still to walk, from the library or subsite on.
            let rest: Vec<String> = std::iter::once(name.clone())
                .chain(
                    path.split('/')
                        .filter(|s| !s.is_empty())
                        .map(str::to_string),
                )
                .collect();
            let listing = match site {
                Ok(site) => self.list_drives(&site).await.map(|drives| (site, drives)),
                Err(err) => Err(err),
            };
            let (current, drives) = match (listing, &url) {
                (Ok(listing), _) => listing,
                // A subsite with permissions of its own can be readable when
                // the site above it is not.
                (Err(err @ (CliError::Forbidden(_) | CliError::NotFound(_))), Some(parent)) => {
                    let Some((taken, subsite)) = self.subsite_on_path(parent, &rest).await? else {
                        return Err(err);
                    };
                    url = Some(subsite_url(parent, &rest[..taken].join("/")));
                    site = subsite;
                    (library, path) = descend(&rest[taken..].join("/"));
                    continue;
                }
                (Err(err), _) => return Err(err),
            };
            if !parsed.library_in_url {
                let located = Located {
                    drive: Some(pick_drive(&drives, &name, false)?.clone()),
                    site: current,
                    path,
                };
                return Ok((located, drives));
            }
            let segments: Vec<&str> = rest.iter().map(String::as_str).collect();
            if let Some((drive, taken)) = drive_at_url_path(&drives, &current.web_url, &segments) {
                let located = Located {
                    drive: Some(drive.clone()),
                    path: normalize_path(&rest[taken..].join("/")),
                    site: current,
                };
                return Ok((located, drives));
            }
            if let Some((taken, subsite)) = self.subsite_on_path(&current.web_url, &rest).await? {
                url = Some(subsite_url(&current.web_url, &rest[..taken].join("/")));
                site = subsite;
                (library, path) = descend(&rest[taken..].join("/"));
                continue;
            }
            let drive = pick_drive(&drives, &name, true).map_err(|err| match err {
                CliError::NotFound(message) => CliError::NotFound(format!(
                    "{message}; no subsite of {} is on that path either",
                    current.web_url
                )),
                err => err,
            })?;
            let located = Located {
                drive: Some(drive.clone()),
                site: current,
                path,
            };
            return Ok((located, drives));
        }
    }

    /// The first subsite on `path`, the segments of a URL path below the
    /// site at `parent_url`, with the number of segments it takes: each
    /// leading run of segments is tried, shortest first, since a subsite
    /// the service does not show can have one below it that it does.
    /// `None` when none is a subsite.
    async fn subsite_on_path(
        &self,
        parent_url: &str,
        path: &[String],
    ) -> Result<Option<(usize, Result<Site>)>> {
        for taken in 1..=path.len() {
            if let Some(subsite) = self.subsite(parent_url, &path[..taken].join("/")).await? {
                return Ok(Some((taken, subsite)));
            }
        }
        Ok(None)
    }

    /// The subsite `segment` of the site at `parent_url`: the subsite, or
    /// the error that denies access to it, which the walk steps into all the
    /// same because a subsite below it can be readable again; `None` when
    /// there is no such subsite, or the service refuses the path as no site
    /// address at all (400). The service can answer a path below a site
    /// with that site itself, so the answer counts only when it is the site
    /// asked for (`same_site_url`). Other failures are reported.
    async fn subsite(&self, parent_url: &str, segment: &str) -> Result<Option<Result<Site>>> {
        let url = subsite_url(parent_url, segment);
        match self
            .resolve_site(&SiteRef::Url(url.clone()), &BTreeMap::new(), None)
            .await
        {
            Ok(site) if same_site_url(&site.web_url, &url) => Ok(Some(Ok(site))),
            Ok(_) | Err(CliError::NotFound(_) | CliError::Api { status: 400, .. }) => Ok(None),
            Err(denied @ CliError::Forbidden(_)) => Ok(Some(Err(denied))),
            Err(err) => Err(err),
        }
    }

    pub(crate) async fn list_children(
        &self,
        site: &Site,
        drive: &Drive,
        path: &str,
        page_url: Option<&str>,
    ) -> Result<ListChildrenResult> {
        match self {
            Backend::Graph(g) => graph::drives::list_children(g, &drive.id, path, page_url).await,
            Backend::Rest(r) => rest::drives::list_children(r, site, drive, path, page_url).await,
        }
    }

    pub(crate) async fn list_children_recursive(
        &self,
        site: &Site,
        drive: &Drive,
        path: &str,
    ) -> Result<Vec<DriveItem>> {
        match self {
            Backend::Graph(g) => graph::drives::list_children_recursive(g, &drive.id, path).await,
            Backend::Rest(r) => rest::drives::list_children_recursive(r, site, drive, path).await,
        }
    }

    pub(crate) async fn get_item(
        &self,
        site: &Site,
        drive: &Drive,
        path: &str,
    ) -> Result<DriveItem> {
        match self {
            Backend::Graph(g) => {
                graph::drives::get_item_with_download_url(g, &drive.id, path).await
            }
            Backend::Rest(r) => rest::drives::get_item(r, site, drive, path).await,
        }
    }

    pub(crate) async fn download_to_writer<W: AsyncWrite + Unpin>(
        &self,
        site: &Site,
        drive: &Drive,
        path: &str,
        writer: &mut W,
    ) -> Result<u64> {
        match self {
            Backend::Graph(g) => {
                graph::download::download_to_writer(g, &drive.id, path, writer).await
            }
            Backend::Rest(r) => {
                rest::download::download_to_writer(r, site, drive, path, writer).await
            }
        }
    }

    pub(crate) async fn search(
        &self,
        drive: &Drive,
        folder: &str,
        query: &str,
        page_url: Option<&str>,
    ) -> Result<SearchResult> {
        match self {
            Backend::Graph(g) => graph::search::search(g, &drive.id, folder, query, page_url).await,
            Backend::Rest(r) => rest::search::search(r, drive, folder, query, page_url).await,
        }
    }
}
