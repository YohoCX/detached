//! App-specific markdown link resolution and scoped inline image loading on top of `render::Markdown`.

use std::any::Any;
use std::ffi::{OsStr, OsString};
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use detached_core::error::{Error, Result as CoreResult};
use detached_core::git::files::{revision_file, slashed, working_file};
use detached_core::os;
use detached_core::state::AppState;
use gpui_kit::{App, Image, Pixels, Point, Task, WeakEntity, Window};
use percent_encoding::percent_decode_str;
use render::{
    Markdown, MarkdownMode, MarkdownOptions, data_image, has_scheme, is_secure_image, is_web,
};
use url::Url;

use super::api::{Links, Location, open};
use super::content::{file_input, repo_inputs};
use super::open::{OpenFrom, open_in};
use kernel::activity::{Activity, Level, Notice};
use kernel::blocking;
use kernel::calls::Scope;
use kernel::resource::{self, Interest, Policy};
use kernel::workspace::Workspace;

type Fetched = Option<Arc<Image>>;

/// Builds `render::MarkdownOptions` for `links` in the current workspace scope.
pub fn markdown_options(links: Links, breaks: bool, cx: &App) -> MarkdownOptions {
    let scope = Workspace::get(cx).scope().clone();
    let mode = match links {
        Links::Repo { .. } | Links::Loose { .. } => MarkdownMode::File,
        Links::Agent { .. } | Links::Forge { .. } => MarkdownMode::Inline,
    };
    markdown_options_in(scope, links, mode, breaks)
}

/// Builds `render::MarkdownOptions` for `links` in an explicit workspace `scope`.
pub fn markdown_options_in(
    scope: Scope,
    links: Links,
    mode: MarkdownMode,
    breaks: bool,
) -> MarkdownOptions {
    let escape_html = matches!(links, Links::Agent { .. });
    let resolve_url = match &links {
        Links::Forge { .. } => {
            let links = links.clone();
            Some(Arc::new(move |url: &str| resolve_url(url, &links)) as render::UrlResolver)
        }
        _ => None,
    };
    let allow_image = {
        let links = links.clone();
        Some(Arc::new(move |url: &str| image_url(&links, url)) as render::ImagePolicy)
    };
    let load_image = matches!(links, Links::Repo { .. } | Links::Loose { .. }).then(|| {
        let (scope, links) = (scope.clone(), links.clone());
        Rc::new(
            move |url: String, from: String, md: WeakEntity<Markdown>, cx: &mut App| {
                load_inline(&scope, &links, url, from, md, cx)
            },
        ) as render::ImageLoader
    });
    let on_link = (!matches!(links, Links::Forge { .. })).then(|| {
        let (scope, links) = (scope.clone(), links.clone());
        let chat = mode == MarkdownMode::Chat;
        Rc::new(move |url: &str, window: &mut Window, cx: &mut App| {
            open_link(&scope, &links, chat, url, window, cx);
        }) as render::LinkHandler
    });
    let on_link_menu = (!matches!(links, Links::Forge { .. })).then(|| {
        let chat = mode == MarkdownMode::Chat;
        Rc::new(
            move |url: &str, pos: Point<Pixels>, window: &mut Window, cx: &mut App| {
                link_menu(&scope, &links, chat, url, pos, window, cx);
            },
        ) as render::LinkMenuHandler
    });
    MarkdownOptions {
        mode,
        breaks,
        escape_html,
        resolve_url,
        allow_image,
        load_image,
        on_link,
        on_link_menu,
    }
}

fn load_inline(
    scope: &Scope,
    links: &Links,
    url: String,
    from: String,
    md: WeakEntity<Markdown>,
    cx: &mut App,
) -> Option<Box<dyn Any>> {
    let (root, rev, path, on) = match links {
        Links::Repo { repo, rev, .. } => {
            let on = repo_inputs(repo, rev.as_deref(), &from);
            (repo.clone(), rev.clone(), from, on)
        }
        Links::Loose { path } => {
            let relative = loose_image_path(&from, path)?;
            let root = path.parent().and_then(Path::to_str)?;
            let on = vec![file_input(root, &relative)];
            (root.into(), None, relative, on)
        }
        _ => return None,
    };
    let repo = matches!(links, Links::Repo { .. });
    let assets = resource::named_for_view(
        cx,
        scope.clone(),
        format!("file.image\0{root}\0{rev:?}\0{path}\0{repo}"),
        Policy {
            fresh_for: None,
            poll: None,
        },
        on,
        move |scope, cx| {
            let image = scope.inline_image(cx, root.clone(), rev.clone(), path.clone());
            kernel::spawn_or(
                cx,
                || Err(detached_core::error::Error::Cancelled),
                async move |cx| {
                    let Some(data) = image.await? else {
                        return Ok(None);
                    };
                    Ok(cx
                        .update(|cx| blocking::run(cx, move || data_image(&data)))
                        .await)
                },
            )
        },
    );
    let scope = scope.clone();
    let sub = cx.observe(&assets, move |assets, cx| {
        let resource = assets.read(cx);
        if !resource.loading() {
            let image: Fetched = if resource.error.is_none() || !scope.is_connected() {
                resource.value.clone().flatten()
            } else {
                None
            };
            md.update(cx, |m, cx| m.set_image(url.clone(), image, cx))
                .ok();
        }
    });
    Some(Box::new((Interest::new(assets, cx), sub)))
}

fn open_link(
    scope: &Scope,
    links: &Links,
    chat: bool,
    url: &str,
    window: &mut Window,
    cx: &mut App,
) {
    if let Links::Agent { folder, rev } = links {
        if Workspace::get(cx).scope().id() != scope.id() {
            return;
        }
        if scope.id().is_local() {
            open_agent_link(url, folder, rev.clone(), cx).detach();
        } else if let Some((path, line)) = agent_path(url) {
            if chat && rev.is_none() && detached_core::report::is_html(&path) {
                super::report::open(scope.clone(), folder.join(path), window, cx);
            } else if let Some((rev, path)) = rev.as_ref().zip(review_path(&path)) {
                open(
                    cx,
                    Location {
                        repo: folder.to_string_lossy().into_owned(),
                        rev: Some(rev.clone()),
                        path: path.to_string_lossy().into_owned(),
                        line,
                        doc: None,
                    },
                );
            } else {
                open_in(
                    cx,
                    vec![folder.join(path)],
                    OpenFrom::Link(scope.clone(), line),
                );
            }
        }
    } else if let Links::Loose { path } = links {
        if let Some(file) = loose_path(url, path) {
            open_in(cx, vec![file], OpenFrom::Link(scope.clone(), None));
        }
    } else if let Links::Repo { repo, rev, path } = links
        && Workspace::get(cx).scope().id() == scope.id()
        && !url.is_empty()
        && !has_scheme(url)
        && let Some(path) = repo_path(url, path)
    {
        open(
            cx,
            Location {
                repo: repo.clone(),
                rev: rev.clone(),
                path,
                line: None,
                doc: None,
            },
        );
    }
}

pub(crate) fn agent_link_menu(
    scope: Scope,
    folder: PathBuf,
    rev: Option<String>,
    chat: bool,
    url: String,
    cx: &App,
) -> Option<ui::Menu> {
    if Workspace::get(cx).scope().id() != scope.id() || agent_path(&url).is_none() {
        return None;
    }
    let reveal = scope.id().is_local() && rev.is_none();
    let links = Links::Agent {
        folder: folder.clone(),
        rev,
    };
    let (s, u) = (scope, url.clone());
    let mut menu = ui::Menu::default().item("Open", move |w, cx| {
        open_link(&s, &links, chat, &u, w, cx);
    });
    if reveal {
        menu = menu.item(super::REVEAL_LABEL, move |_, cx| {
            reveal_agent_link(&url, &folder, cx).detach();
        });
    }
    Some(menu)
}

fn link_menu(
    scope: &Scope,
    links: &Links,
    chat: bool,
    url: &str,
    pos: Point<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    let mut menu = ui::Menu::default();
    let local = scope.id().is_local();
    match links {
        Links::Agent { folder, rev } => {
            if let Some(menu) = agent_link_menu(
                scope.clone(),
                folder.clone(),
                rev.clone(),
                chat,
                url.to_owned(),
                cx,
            ) {
                menu.show(pos, window, cx);
            }
            return;
        }
        Links::Loose { path } => {
            let Some(file) = loose_path(url, path) else {
                return;
            };
            let (s, l, u) = (scope.clone(), links.clone(), url.to_owned());
            menu = menu.item("Open", move |w, cx| open_link(&s, &l, chat, &u, w, cx));
            if local {
                menu = menu.item(super::REVEAL_LABEL, super::reveal_menu_item(file));
            }
        }
        Links::Repo { repo, rev, path } => {
            if Workspace::get(cx).scope().id() != scope.id() || url.is_empty() || has_scheme(url) {
                return;
            }
            let Some(rel) = repo_path(url, path) else {
                return;
            };
            let (s, l, u) = (scope.clone(), links.clone(), url.to_owned());
            menu = menu.item("Open", move |w, cx| open_link(&s, &l, chat, &u, w, cx));
            if local && rev.is_none() {
                let abs = PathBuf::from(ui::menu::checkout_path(repo, &rel));
                menu = menu.item(super::REVEAL_LABEL, super::reveal_menu_item(abs));
            }
        }
        Links::Forge { .. } => return,
    }
    menu.show(pos, window, cx);
}

/// First non-web, non-anchor file link URL in `links`, in document order.
pub(crate) fn first_agent_file_link(links: &[String]) -> Option<&str> {
    links
        .iter()
        .map(String::as_str)
        .find(|url| !is_web(url) && !url.starts_with('#') && agent_path(url).is_some())
}

/// Where an image loads from: a data or https URL, or a path in the repo; None when it does not.
fn image_url(links: &Links, url: &str) -> Option<String> {
    match links {
        Links::Agent { .. } => None,
        Links::Repo { path, .. } if !has_scheme(url) => repo_path(url, path),
        Links::Repo { .. } => is_secure_image(url).then(|| url.into()),
        Links::Loose { path } => {
            (is_secure_image(url) || loose_image_path(url, path).is_some()).then(|| url.into())
        }
        Links::Forge {
            project_url,
            gitlab,
            ..
        } => {
            let url = resolve_url(url, links);
            let upload = format!("{}/uploads/", project_url.trim_end_matches('/'));
            (is_secure_image(&url) && !(*gitlab && url.starts_with(&upload))).then_some(url)
        }
    }
}

enum AgentFile {
    Repo(Location),
    External(PathBuf),
}

fn network_path(path: &[u8]) -> bool {
    matches!(path, [b'/' | b'\\', b'/' | b'\\', ..]) || path.starts_with(br"\??\")
}

#[cfg(windows)]
fn unsafe_windows_path(path: &Path) -> bool {
    use std::io::ErrorKind;

    let Ok(path) = std::path::absolute(path) else {
        return true;
    };
    if network_path(path.as_os_str().as_encoded_bytes()) {
        return true;
    }
    // Preserve dots and spaces at the end of intermediate names.
    let mut verbatim = OsString::from(r"\\?\");
    verbatim.push(path);
    let path = Path::new(&verbatim).components().as_path();
    let prefixes: Vec<_> = path.ancestors().collect();
    for prefix in prefixes.into_iter().rev() {
        match prefix.symlink_metadata() {
            // Windows reports junctions as symlinks here.
            Ok(meta) if meta.is_symlink() => return true,
            Ok(_) => {}
            Err(e) => return e.kind() != ErrorKind::NotFound,
        }
    }
    false
}

fn local_path(url: &str) -> Option<PathBuf> {
    let bytes: Vec<_> = percent_decode_str(url).collect();
    if bytes.is_empty() || bytes.contains(&0) {
        return None;
    }
    let path = if url
        .get(..7)
        .is_some_and(|s| s.eq_ignore_ascii_case("file://"))
    {
        let (host, _) = url[7..].split_once('/')?;
        if (!host.is_empty() && !host.eq_ignore_ascii_case("localhost"))
            || network_path(&bytes[7 + host.len()..])
        {
            return None;
        }
        let uri = Url::parse(url).ok()?;
        if uri.has_host() {
            return None;
        }
        uri.to_file_path().ok()?
    } else {
        #[cfg(unix)]
        let path = {
            use std::os::unix::ffi::OsStringExt;
            PathBuf::from(OsString::from_vec(bytes))
        };
        #[cfg(not(unix))]
        let path = PathBuf::from(String::from_utf8(bytes).ok()?);
        if has_scheme(url) && !path.is_absolute() {
            return None;
        }
        path
    };
    (!network_path(path.as_os_str().as_encoded_bytes())).then_some(path)
}

fn review_path(path: &Path) -> Option<OsString> {
    let mut parts = Vec::new();
    for part in path.components() {
        match part {
            Component::Normal(name) => parts.push(name),
            Component::CurDir => {}
            Component::ParentDir if parts.pop().is_some() => {}
            _ => return None,
        }
    }
    Some(parts.join(OsStr::new("/")))
}

fn agent_path(url: &str) -> Option<(PathBuf, Option<u32>)> {
    let (url, anchor) = url.split_once('#').unwrap_or((url, ""));
    let line = anchor.strip_prefix('L').and_then(|n| n.parse().ok());
    let (url, suffix) = url
        .rsplit_once(':')
        .and_then(|(path, n)| n.parse().ok().map(|line| (path, Some(line))))
        .unwrap_or((url, None));
    Some((local_path(url)?, line.or(suffix)))
}

fn resolve_in_repos(path: &Path, repos: &[(Option<String>, String)]) -> Option<PathBuf> {
    if path.is_absolute() {
        return None;
    }
    let clean: PathBuf = path
        .components()
        .skip_while(|c| matches!(c, Component::CurDir))
        .collect();
    let try_repo = |repo: &str, rel: &Path| -> Option<PathBuf> {
        if network_path(repo.as_bytes()) {
            return None;
        }
        let root = Path::new(repo);
        #[cfg(windows)]
        if unsafe_windows_path(root) {
            return None;
        }
        let root = os::canonical(root).ok()?;
        let candidate = root.join(rel);
        if network_path(candidate.as_os_str().as_encoded_bytes()) {
            return None;
        }
        #[cfg(windows)]
        if unsafe_windows_path(&candidate) {
            return None;
        }
        let real = os::canonical(&candidate).ok()?;
        (!network_path(real.as_os_str().as_encoded_bytes())
            && real.is_file()
            && real.starts_with(&root))
        .then_some(real)
    };
    for (name, repo) in repos {
        if let Some(rest) = name
            .as_deref()
            .filter(|n| !n.is_empty())
            .and_then(|n| clean.strip_prefix(n).ok())
            .filter(|r| !r.as_os_str().is_empty())
            && let Some(real) = try_repo(repo, rest)
        {
            return Some(real);
        }
    }
    let mut parts = clean.components();
    if let Some(Component::Normal(first)) = parts.next() {
        let rest = parts.as_path();
        if !rest.as_os_str().is_empty() {
            for (_, repo) in repos {
                if Path::new(repo).file_name() == Some(first)
                    && let Some(real) = try_repo(repo, rest)
                {
                    return Some(real);
                }
            }
        }
    }
    for (_, repo) in repos {
        if let Some(real) = try_repo(repo, &clean) {
            return Some(real);
        }
    }
    None
}

#[cfg(test)]
fn agent_file(
    url: &str,
    folder: &Path,
    repos: &[String],
    review: Option<(&AppState, &str)>,
) -> CoreResult<Option<AgentFile>> {
    let named: Vec<_> = repos.iter().map(|r| (None, r.clone())).collect();
    agent_file_in(url, folder, &named, review)
}

fn agent_file_in(
    url: &str,
    folder: &Path,
    repos: &[(Option<String>, String)],
    review: Option<(&AppState, &str)>,
) -> CoreResult<Option<AgentFile>> {
    let Some((path, line)) = agent_path(url) else {
        return Ok(None);
    };
    let location = |repo, rev, path| {
        AgentFile::Repo(Location {
            repo,
            rev,
            path,
            line,
            doc: None,
        })
    };
    if let Some((core, rev)) = review
        && let Some(relative) = review_path(&path)
    {
        if network_path(folder.as_os_str().as_encoded_bytes()) {
            return Ok(None);
        }
        #[cfg(windows)]
        if unsafe_windows_path(folder) {
            return Ok(None);
        }
        if let (Some(repo), Some(path)) = (folder.to_str(), relative.to_str())
            && revision_file(&core.env(), folder, rev, path)?
        {
            return Ok(Some(location(
                repo.to_owned(),
                Some(rev.to_owned()),
                path.to_owned(),
            )));
        }
        return Err(Error::Other(format!(
            "File not found at {rev}: {}",
            path.display()
        )));
    }

    let direct = folder.join(&path);
    if network_path(direct.as_os_str().as_encoded_bytes()) {
        return Ok(None);
    }
    #[cfg(windows)]
    if unsafe_windows_path(&direct) {
        return Ok(None);
    }
    let real = match os::canonical(&direct) {
        Ok(real) => real,
        Err(e) => match resolve_in_repos(&path, repos) {
            Some(real) => real,
            None => return Err(Error::Other(format!("{}: {e}", direct.display()))),
        },
    };
    if network_path(real.as_os_str().as_encoded_bytes()) {
        return Ok(None);
    }
    if !real.is_file() {
        return Err(Error::Other(format!("Not a file: {}", direct.display())));
    }
    let repo = repos
        .iter()
        .filter_map(|(_, repo)| {
            if network_path(repo.as_bytes()) {
                return None;
            }
            let root = Path::new(repo);
            #[cfg(windows)]
            if unsafe_windows_path(root) {
                return None;
            }
            let root = os::canonical(root).ok()?;
            let relative = real.strip_prefix(&root).ok()?;
            let path = slashed(relative.to_str()?);
            working_file(&root, &path).then_some((repo, path, relative.components().count()))
        })
        .min_by_key(|(_, _, depth)| *depth);
    Ok(Some(match repo {
        Some((repo, path, _)) => location(repo.clone(), None, path),
        None => AgentFile::External(real),
    }))
}

fn is_data(path: &Path) -> bool {
    let ext = path
        .extension()
        .and_then(OsStr::to_str)
        .map(str::to_ascii_lowercase);
    matches!(
        ext.as_deref(),
        Some("json" | "jsonl" | "txt" | "md" | "csv" | "tsv" | "log" | "yaml" | "yml" | "toml")
            | Some("xml" | "png" | "jpg" | "jpeg" | "gif" | "webp" | "pdf")
            | Some("xlsx" | "xls" | "docx" | "doc" | "pptx")
            | Some("odt" | "ods" | "rtf" | "numbers" | "pages" | "key")
    )
}

fn open_agent_link(url: &str, folder: &Path, rev: Option<String>, cx: &mut App) -> Task<()> {
    let workspace = Workspace::get(cx);
    let origin = (
        workspace.scope().id().clone(),
        workspace.session_id().to_owned(),
    );
    let repos: Vec<_> = workspace
        .session_repos()
        .iter()
        .chain(workspace.repos())
        .map(|r| (Some(r.name.clone()), r.path.clone()))
        .collect();
    let (url, folder) = (url.to_owned(), folder.to_owned());
    let core = kernel::core(cx).clone();
    let job = blocking::run(cx, move || {
        agent_file_in(
            &url,
            &folder,
            &repos,
            rev.as_deref().map(|rev| (&*core, rev)),
        )
    });
    kernel::spawn(cx, async move |cx| {
        let result = job.await;
        let external = cx.update(|cx| {
            let current = Workspace::get(cx);
            if (current.scope().id(), current.session_id()) != (&origin.0, origin.1.as_str()) {
                return None;
            }
            match result {
                Ok(Some(AgentFile::Repo(loc))) => open(cx, loc),
                Ok(Some(AgentFile::External(path))) => {
                    return Some(if is_data(&path) {
                        blocking::run(cx, move || os::open_path(&path))
                    } else {
                        super::run_reveal(path, cx)
                    });
                }
                Ok(None) => {}
                Err(e) => link_error(e, cx),
            }
            None
        });
        if let Some(job) = external
            && let Err(e) = job.await
        {
            cx.update(|cx| link_error(e, cx));
        }
    })
}

pub(crate) fn reveal_agent_link(url: &str, folder: &Path, cx: &mut App) -> Task<()> {
    let workspace = Workspace::get(cx);
    let origin = (
        workspace.scope().id().clone(),
        workspace.session_id().to_owned(),
    );
    let repos: Vec<_> = workspace
        .session_repos()
        .iter()
        .chain(workspace.repos())
        .map(|r| (Some(r.name.clone()), r.path.clone()))
        .collect();
    let (url, folder) = (url.to_owned(), folder.to_owned());
    let job = blocking::run(cx, move || agent_file_in(&url, &folder, &repos, None));
    kernel::spawn(cx, async move |cx| {
        let result = job.await;
        let reveal = cx.update(|cx| {
            let current = Workspace::get(cx);
            if (current.scope().id(), current.session_id()) != (&origin.0, origin.1.as_str()) {
                return None;
            }
            match result {
                Ok(Some(AgentFile::Repo(loc))) => {
                    let path = PathBuf::from(ui::menu::checkout_path(&loc.repo, &loc.path));
                    Some(super::run_reveal(path, cx))
                }
                Ok(Some(AgentFile::External(path))) => Some(super::run_reveal(path, cx)),
                Ok(None) => None,
                Err(e) => {
                    super::reveal_error(e, cx);
                    None
                }
            }
        });
        if let Some(job) = reveal
            && let Err(e) = job.await
        {
            cx.update(|cx| super::reveal_error(e, cx));
        }
    })
}

pub(super) fn link_error(error: Error, cx: &mut App) {
    Activity::global(cx).update(cx, |a, cx| {
        a.notify(
            Notice {
                level: Level::Error,
                title: "Could not open file link".into(),
                body: Some(error.to_string()),
                ..Notice::default()
            },
            cx,
        );
    });
}

fn repo_path(url: &str, from: &str) -> Option<String> {
    let mut base = Url::parse("file:///").ok()?;
    base.path_segments_mut()
        .ok()?
        .pop_if_empty()
        .extend(from.split('/'));
    let joined = base.join(url).ok()?;
    if joined.has_host() || network_path(url.as_bytes()) {
        return None;
    }
    let path = joined.path().strip_prefix('/')?;
    let path = percent_decode_str(path).decode_utf8().ok()?;
    let relative = Path::new(path.as_ref())
        .components()
        .all(|part| matches!(part, Component::Normal(name) if name != ".git"));
    (!path.is_empty() && !network_path(path.as_bytes()) && relative).then(|| path.into_owned())
}

fn loose_path(url: &str, from: &Path) -> Option<PathBuf> {
    if url.is_empty() || has_scheme(url) || network_path(url.as_bytes()) {
        return None;
    }
    let joined = Url::from_file_path(from).ok()?.join(url).ok()?;
    let path = joined.to_file_path().ok()?;
    (!joined.has_host() && !network_path(path.as_os_str().as_encoded_bytes())).then_some(path)
}

fn loose_image_path(url: &str, from: &Path) -> Option<String> {
    let path = loose_path(url, from)?;
    Some(slashed(path.strip_prefix(from.parent()?).ok()?.to_str()?))
}

/// GitLab uploads under the project, other root-relative URLs under the base URL, relative ones
/// against the project; repo files keep theirs.
fn resolve_url(url: &str, links: &Links) -> String {
    let Links::Forge {
        project_url,
        base_url,
        gitlab,
    } = links
    else {
        return url.into();
    };
    let project = project_url.trim_end_matches('/');
    if has_scheme(url) || url.starts_with('#') {
        return url.into();
    }
    if url.starts_with('/') {
        let uploads = *gitlab && url.starts_with("/uploads/");
        return format!("{}{url}", if uploads { project } else { base_url });
    }
    let joined = Url::parse(&format!("{project}/")).and_then(|base| base.join(url));
    joined.map_or_else(|_| url.into(), String::from)
}

#[cfg(test)]
mod tests {
    use super::*;
    use detached_core::api;
    use futures::channel::oneshot;
    use gpui_kit::TestAppContext;

    fn prepare(text: &str, links: &Links, breaks: bool) -> String {
        markdown_options_in(
            Scope::local(String::new()),
            links.clone(),
            MarkdownMode::Inline,
            breaks,
        )
        .prepare(text)
        .0
    }

    fn repo(path: &str) -> Links {
        Links::Repo {
            repo: "/r".into(),
            rev: None,
            path: path.into(),
        }
    }

    fn agent() -> Links {
        Links::Agent {
            folder: "/r".into(),
            rev: None,
        }
    }

    fn gitlab() -> Links {
        Links::Forge {
            project_url: "https://git.example.com/gitlab/group/app".into(),
            base_url: "https://git.example.com/gitlab".into(),
            gitlab: true,
        }
    }

    fn github() -> Links {
        Links::Forge {
            project_url: "https://github.com/owner/app".into(),
            base_url: "https://github.com".into(),
            gitlab: false,
        }
    }

    #[test]
    fn agent_image_policy_blocks_every_url() {
        let links = agent();
        for url in [
            "https://example.invalid/a.png",
            "http://example.invalid/a.png",
            "data:image/png;base64,abc",
            "a.png",
        ] {
            assert_eq!(image_url(&links, url), None);
        }
    }

    #[test]
    fn agent_file_links_resolve_in_the_deepest_repo_and_keep_the_line() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        let folder = repo.join("docs");
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("a b.txt");
        std::fs::write(&file, "text").unwrap();
        std::fs::write(folder.join("Dockerfile"), "text").unwrap();
        let repos = [dir.path(), &repo].map(|p| p.to_str().unwrap().to_owned());
        let uri = Url::from_file_path(&file).unwrap();
        let localhost = uri.as_str().replacen("file://", "file://localhost", 1);
        let urls = [
            ("a%20b.txt:2".into(), "a b.txt", 2),
            (format!("{}#L3", file.display()), "a b.txt", 3),
            (format!("{uri}#L4"), "a b.txt", 4),
            (format!("{uri}:5"), "a b.txt", 5),
            ("Dockerfile:6".into(), "Dockerfile", 6),
            (format!("{localhost}#L7"), "a b.txt", 7),
        ];
        for (url, path, line) in urls {
            let Some(AgentFile::Repo(loc)) = agent_file(&url, &folder, &repos, None).unwrap()
            else {
                panic!("{url} should open in the repo");
            };
            assert_eq!(loc.repo, repos[1]);
            assert_eq!(loc.path, format!("docs/{path}"));
            assert_eq!(loc.line, Some(line));
        }
    }

    #[test]
    fn agent_file_links_match_multi_segment_repo_names() {
        let dir = tempfile::tempdir().unwrap();
        let api = dir.path().join("group/api");
        let web = dir.path().join("group/web");
        std::fs::create_dir_all(&api).unwrap();
        std::fs::create_dir_all(&web).unwrap();
        std::fs::write(api.join("shared.txt"), "api").unwrap();
        std::fs::write(web.join("shared.txt"), "web").unwrap();
        let api_str = os::canonical(&api).unwrap().to_str().unwrap().to_owned();
        let web_str = os::canonical(&web).unwrap().to_str().unwrap().to_owned();
        let repos = vec![
            (Some("group/api".into()), api_str.clone()),
            (Some("group/web".into()), web_str.clone()),
        ];
        let Some(AgentFile::Repo(loc)) =
            agent_file_in("group/web/shared.txt#L2", dir.path(), &repos, None).unwrap()
        else {
            panic!("multi-segment prefixed link should resolve to group/web");
        };
        assert_eq!(loc.repo, web_str);
        assert_eq!(loc.path, "shared.txt");
        assert_eq!(loc.line, Some(2));
    }

    #[test]
    fn agent_file_links_distinguish_external_missing_and_unsupported_targets() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        let file = dir.path().join("repo-outside.json");
        std::fs::write(&file, "{}").unwrap();
        let repos = [repo.to_str().unwrap().to_owned()];
        let Some(AgentFile::External(path)) =
            agent_file("../repo-outside.json", &repo, &repos, None).unwrap()
        else {
            panic!("the file should open externally");
        };
        assert_eq!(path, os::canonical(&file).unwrap());
        assert!(agent_file("missing.json", &repo, &repos, None).is_err());
        for url in [
            "",
            "#heading",
            "javascript:alert(1)",
            "//host/file",
            "file://host/file",
        ] {
            assert!(
                agent_file(url, &repo, &repos, None).unwrap().is_none(),
                "{url}"
            );
        }
    }

    #[test]
    fn agent_file_links_open_external_documents_as_data() {
        for ext in [
            "json", "XLSX", "xls", "docx", "doc", "pptx", "odt", "ods", "rtf", "numbers", "pages",
            "key",
        ] {
            assert!(is_data(&Path::new("report").with_extension(ext)), "{ext}");
        }
        for ext in ["exe", "bat", "cmd", "ps1", "sh", "app"] {
            assert!(!is_data(&Path::new("report").with_extension(ext)), "{ext}");
        }
    }

    #[test]
    fn agent_file_links_reject_network_paths_during_parsing() {
        for url in [
            r"\\host.invalid\share\file.txt",
            r"/\host.invalid/share/file.txt",
            "//host.invalid/share/file.txt",
            "%5c%5Chost.invalid%5cshare%5cfile.txt",
            "%2F%2fhost.invalid/share/file.txt",
            "file://host.invalid/share/file.txt",
            "file://localhost//host.invalid/share/file.txt",
            "file://localhost/%5chost.invalid/share/file.txt",
            "FILE:////host.invalid/share/file.txt",
            "file:///%5chost.invalid/share/file.txt",
            "file:///%2Fhost.invalid/share/file.txt",
            r"\\?\C:\file.txt",
            r"\\.\C:\file.txt",
        ] {
            assert!(local_path(url).is_none(), "{url}");
        }
    }

    #[test]
    fn agent_file_links_refuse_directory_links_on_windows() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("target");
        std::fs::create_dir(&target).unwrap();
        std::fs::write(target.join("report.json"), "{}").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&target, dir.path().join("alias")).unwrap();
        #[cfg(windows)]
        assert!(
            std::process::Command::new("cmd")
                .args(["/D", "/C", "mklink", "/J", "alias", "target"])
                .current_dir(dir.path())
                .status()
                .unwrap()
                .success()
        );
        let file = agent_file("alias/report.json", dir.path(), &[], None).unwrap();
        assert_eq!(file.is_none(), cfg!(windows));
        let repos = [dir.path().join("alias").to_str().unwrap().to_owned()];
        let file = agent_file("target/report.json", dir.path(), &repos, None)
            .unwrap()
            .unwrap();
        assert_eq!(matches!(file, AgentFile::Repo(_)), cfg!(unix));
    }

    #[test]
    fn agent_file_links_treat_nested_checkouts_and_git_metadata_as_external() {
        let sb = detached_core::git::testutil::Sandbox::new();
        let repo = sb.dir.path();
        sb.git(repo, &["init", "-q"]);
        let nested = repo.join("nested");
        std::fs::create_dir(&nested).unwrap();
        sb.git(&nested, &["init", "-q"]);
        std::fs::write(nested.join("README.md"), "nested").unwrap();
        let repos = [repo.to_str().unwrap().to_owned()];
        for url in ["nested/README.md", ".git/config"] {
            let Some(AgentFile::External(path)) = agent_file(url, repo, &repos, None).unwrap()
            else {
                panic!("{url} should use external handling");
            };
            assert_eq!(path, os::canonical(&repo.join(url)).unwrap());
        }
    }

    #[test]
    fn agent_file_links_never_substitute_non_utf8_filename_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path();
        let uri = Url::from_directory_path(repo).unwrap();
        let encoded_uri = format!("{uri}a%FF.txt");
        let urls = ["a%FF.txt", &encoded_uri];
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            let name = OsStr::from_bytes(b"a\xff.txt");
            std::fs::write(repo.join("a\u{fffd}.txt"), "different").unwrap();
            let repos = [repo.to_str().unwrap().to_owned()];
            for url in urls {
                assert_eq!(local_path(url).unwrap().file_name(), Some(name));
                assert!(agent_file(url, repo, &repos, None).is_err());
            }
            #[cfg(not(target_os = "macos"))]
            {
                let original = repo.join(name);
                std::fs::write(&original, "original").unwrap();
                for url in urls {
                    let Some(AgentFile::External(path)) =
                        agent_file(url, repo, &repos, None).unwrap()
                    else {
                        panic!("{url} must preserve the original native filename");
                    };
                    assert_eq!(path, os::canonical(&original).unwrap());
                }
            }
        }
        #[cfg(not(unix))]
        for url in urls {
            assert!(local_path(url).is_none(), "{url}");
        }
    }

    #[test]
    fn agent_file_links_use_the_review_tree_for_relative_paths() {
        let sb = detached_core::git::testutil::Sandbox::new();
        let repo = sb.dir.path();
        sb.git(repo, &["init", "-q"]);
        let rev = sb.commit(repo, "reviewed.txt", "reviewed", "review");
        std::fs::rename(repo.join("reviewed.txt"), repo.join("local.txt")).unwrap();
        let review = Some((&sb.state, rev.as_str()));
        let Some(AgentFile::Repo(loc)) =
            agent_file("./docs/../reviewed.txt:7", repo, &[], review).unwrap()
        else {
            panic!("the file should open from the review tree");
        };
        assert_eq!(loc.rev, Some(rev.clone()));
        assert_eq!(loc.path, "reviewed.txt");
        assert_eq!(loc.line, Some(7));
        let error = agent_file("local.txt", repo, &[], review).err().unwrap();
        assert!(error.to_string().contains("local.txt"));
    }

    #[gpui_kit::test]
    fn agent_file_links_leave_the_new_session_preview_alone(cx: &mut TestAppContext) {
        use detached_core::git::testutil::Sandbox;
        use kernel::doc::Doc;
        use kernel::workspace::Event;

        let sb = Sandbox::new();
        let repo = sb.path("repo");
        std::fs::create_dir(&repo).unwrap();
        sb.git(&repo, &["init", "-q"]);
        sb.commit(&repo, "README.md", "readme", "initial");
        api::add_folder(&sb.state, None, repo.to_str().unwrap().into()).unwrap();
        api::assign_ids(&sb.state).unwrap();
        let ready = cx.update(|cx| {
            kernel::init(Arc::new(sb.state), cx);
            let (tx, rx) = oneshot::channel();
            let mut tx = Some(tx);
            cx.subscribe(&Workspace::global(cx), move |_, event, _| {
                if matches!(event, Event::Switched)
                    && let Some(tx) = tx.take()
                {
                    tx.send(()).unwrap();
                }
            })
            .detach();
            rx
        });
        cx.executor().allow_parking();
        cx.foreground_executor().block_test(ready).unwrap();
        let preview = Doc::from(Location {
            repo: repo.display().to_string(),
            path: "preview.txt".into(),
            rev: None,
            line: None,
            doc: None,
        });
        let job = cx.update(|cx| {
            let w = Workspace::get(cx);
            assert_eq!(w.repos().len(), 1);
            let ws = w.id().unwrap().to_owned();
            let other = serde_json::from_value(serde_json::json!({
                "id": "other", "name": "Other", "members": [], "created": 0
            }))
            .unwrap();
            let job = open_agent_link("README.md", &repo, None, cx);
            Workspace::global(cx).update(cx, |w, cx| {
                w.session_adopted(&ws, other, cx);
                assert_eq!(w.session_id(), "other");
                w.set_shown(Some(preview.clone()), cx);
            });
            job
        });
        cx.foreground_executor().block_test(job);
        cx.read(|cx| assert_eq!(Workspace::get(cx).shown(), Some(&preview)));
    }

    #[test]
    fn loose_markdown_resolves_links_and_keeps_inline_images_in_its_folder() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("docs");
        let path = folder.join("guide.md");
        assert_eq!(
            loose_path("img/a%20b.svg", &path),
            Some(folder.join("img/a b.svg"))
        );
        assert_eq!(
            loose_path("../other.md", &path),
            Some(dir.path().join("other.md"))
        );
        let links = Links::Loose { path };
        assert_eq!(
            image_url(&links, "img/a%20b.svg").as_deref(),
            Some("img/a%20b.svg")
        );
        assert_eq!(image_url(&links, "../a.svg"), None);
        assert_eq!(image_url(&links, "//example.com/a.svg"), None);
        assert_eq!(image_url(&links, "file:///a.svg"), None);
    }

    #[test]
    fn loads_relative_images_from_the_repo_and_links_insecure_ones() {
        let md = "![a](img/a.png) ![b](/b.svg) ![c](https://x/c.png) ![d](http://x/d.png) ![e](../e.gif)";
        let links = repo("docs/README.md");
        let want = md.replace("![d](http://x/d.png)", "[d](<http://x/d.png>)");
        assert_eq!(prepare(md, &links, false), want);
        let urls = [
            "img/a.png",
            "/b.svg",
            "https://x/c.png",
            "http://x/d.png",
            "../e.gif",
        ];
        let urls = urls.map(|u| image_url(&links, u));
        let want = ["docs/img/a.png", "b.svg", "https://x/c.png", "", "e.gif"];
        assert_eq!(urls, want.map(|u| (!u.is_empty()).then(|| u.to_string())));
        assert_eq!(
            prepare("![](http://x/a_b.png) ![]()", &links, false),
            r"[http\:\/\/x\/a\_b\.png](<http://x/a_b.png>) "
        );
    }

    #[test]
    fn resolves_repo_links() {
        assert_eq!(
            repo_path("b.md#part", "docs/a.md").as_deref(),
            Some("docs/b.md")
        );
        assert_eq!(
            repo_path("b.md", "docs/a#b%2Fc/guide.md").as_deref(),
            Some("docs/a#b%2Fc/b.md")
        );
        assert_eq!(
            repo_path("../src/x%20y.ts?plain=1", "docs/a.md").as_deref(),
            Some("src/x y.ts")
        );
        assert_eq!(
            repo_path("/LICENSE", "docs/deep/a.md").as_deref(),
            Some("LICENSE")
        );
    }

    #[test]
    fn repo_markdown_paths_reject_decoded_network_prefixes_and_invalid_utf8() {
        for url in [
            r"\\localhost\share\file.txt",
            "/%2f%2fhost/share/file.txt",
            "a%ff.txt",
        ] {
            assert!(repo_path(url, "docs/a.md").is_none(), "{url}");
        }
    }

    #[test]
    fn resolves_links_against_the_project_and_the_base_url() {
        let cases = [
            (
                "/uploads/abc/x.png",
                gitlab(),
                "https://git.example.com/gitlab/group/app/uploads/abc/x.png",
            ),
            (
                "/group/other",
                gitlab(),
                "https://git.example.com/gitlab/group/other",
            ),
            (
                "docs/a.md",
                gitlab(),
                "https://git.example.com/gitlab/group/app/docs/a.md",
            ),
            ("../b", github(), "https://github.com/owner/b"),
            ("/uploads/x", github(), "https://github.com/uploads/x"),
            ("https://a.b/c", gitlab(), "https://a.b/c"),
            ("#top", gitlab(), "#top"),
        ];
        for (url, links, want) in cases {
            assert_eq!(resolve_url(url, &links), want, "{url}");
        }
    }

    #[test]
    fn shows_gitlab_uploads_and_non_https_images_as_links() {
        let md = "![shot](/uploads/abc/x.png) ![plain](http://x/y.png) ![ok](https://x/z.png)";
        assert_eq!(
            prepare(md, &gitlab(), true),
            "[shot](<https://git.example.com/gitlab/group/app/uploads/abc/x.png>) [plain](<http://x/y.png>) ![ok](https://x/z.png)"
        );
        assert_eq!(
            resolve_url("src/a.ts", &gitlab()),
            "https://git.example.com/gitlab/group/app/src/a.ts"
        );
    }
}
