//! App-specific markdown link resolution and scoped inline image loading on top of `kit::markdown`.

pub(super) mod policy;
pub mod web;

use std::any::Any;
use std::ffi::{OsStr, OsString};
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use detached_core::any_path;
use detached_core::error::{Error, Result as CoreResult};
use detached_core::git::files::{revision_file, slashed, working_file};
use detached_core::links::{self, is_network_path as network_path};
use detached_core::os;
use detached_core::state::AppState;
use gpui_kit::{App, Image, Pixels, Point, Task, WeakEntity, Window};
use kit::controls::{Menu, item, menu, show_menu};
use kit::markdown::{
    ImageLoader, ImagePolicy, LinkHandler, LinkMenuHandler, Markdown, Options, UrlResolver,
    data_image, has_scheme, is_safe_image, percent_decode,
};
use url::Url;

use super::api::{Links, Location, open};
use super::content::{file_input, repo_inputs};
use super::open::{OpenFrom, open_in};
use kernel::activity::{Level, Notice};
use kernel::blocking;
use kernel::calls::Scope;
use kernel::resource::{self, Interest, Policy};
use kernel::workspace::Workspace;

type Fetched = Option<Arc<Image>>;

/// In the current workspace.
pub fn markdown_options(links: Links, cx: &App) -> Options {
    markdown_options_in(Workspace::get(cx).scope().clone(), links, false)
}

/// Links in a `chat` open HTML of another machine as a report.
pub fn markdown_options_in(scope: Scope, links: Links, chat: bool) -> Options {
    let page = matches!(links, Links::Repo { .. } | Links::Loose { .. });
    let escape_html = matches!(links, Links::Agent { .. });
    let resolve_url = match &links {
        Links::Forge { .. } => {
            let links = links.clone();
            Some(Arc::new(move |url: &str| resolve_url(url, &links)) as UrlResolver)
        }
        _ => None,
    };
    let allow_image = {
        let links = links.clone();
        Some(Arc::new(move |url: &str| image_url(&links, url)) as ImagePolicy)
    };
    let load_image = page.then(|| {
        let (scope, links) = (scope.clone(), links.clone());
        Rc::new(
            move |url: String, from: String, md: WeakEntity<Markdown>, cx: &mut App| {
                load_inline(&scope, &links, url, from, md, cx)
            },
        ) as ImageLoader
    });
    let on_link = (!matches!(links, Links::Forge { .. })).then(|| {
        let (scope, links) = (scope.clone(), links.clone());
        Rc::new(move |url: &str, window: &mut Window, cx: &mut App| {
            open_link(&scope, &links, chat, url, window, cx);
        }) as LinkHandler
    });
    let on_link_menu = (!matches!(links, Links::Forge { .. })).then(|| {
        Rc::new(
            move |url: &str, pos: Point<Pixels>, window: &mut Window, cx: &mut App| {
                link_menu(&scope, &links, chat, url, pos, window, cx);
            },
        ) as LinkMenuHandler
    });
    Options {
        page,
        breaks: !page,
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
            let root = any_path::dir_name(path.to_str()?);
            if root.is_empty() {
                return None;
            }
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
                || Err(kernel::app_closed()),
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
    if policy::open_policy_link(scope, links, url, cx) {
        return;
    }
    if matches!(links, Links::Agent { .. }) && Workspace::get(cx).scope().id() != scope.id() {
        return;
    }
    if let Links::Agent { folder, rev } = links {
        if scope.id().is_local() {
            open_agent_link(url, folder, rev.clone(), cx).detach();
        } else if let Some((path, line)) = remote_agent_path(url) {
            let folder = folder.to_string_lossy();
            if chat
                && rev.is_none()
                && detached_core::report::is_html(Path::new(any_path::base_name(&path)))
            {
                let target = if any_path::home_tail(&path).is_some() {
                    path
                } else {
                    any_path::join(&folder, &path)
                };
                super::report::open(scope.clone(), PathBuf::from(target), window, cx);
            } else if let Some((rev, path)) = rev.as_ref().zip(remote_review_path(&folder, &path)) {
                open(
                    cx,
                    Location {
                        repo: folder.into_owned(),
                        rev: Some(rev.clone()),
                        path,
                        line,
                        doc: None,
                    },
                );
            } else {
                let paths = remote_agent_candidates(&folder, &path, cx);
                open_in(cx, paths, OpenFrom::Link(scope.clone(), line));
            }
        }
    } else if let Links::Loose { path } = links
        && let Some(file) = loose_path(url, path)
    {
        let line = policy::anchor_line(url);
        open_in(cx, vec![file], OpenFrom::Link(scope.clone(), line));
    } else if let Links::Repo { repo, rev, path } = links
        && Workspace::get(cx).scope().id() == scope.id()
        && !url.is_empty()
        && let Some(path) = repo_path(url, path)
    {
        let loc = Location {
            repo: repo.clone(),
            rev: rev.clone(),
            path,
            line: policy::anchor_line(url),
            doc: None,
        };
        open(cx, loc);
    }
}

fn is_agent_file_link(url: &str, local: bool) -> bool {
    if policy::agent_uses_policy_on(url, cfg!(windows) || !local) {
        return false;
    }
    if local {
        agent_path(url).is_some()
    } else {
        remote_agent_path(url).is_some()
    }
}

pub(crate) fn agent_link_menu(
    scope: Scope,
    folder: PathBuf,
    rev: Option<String>,
    chat: bool,
    url: String,
    cx: &App,
) -> Option<Menu> {
    let local = scope.id().is_local();
    if Workspace::get(cx).scope().id() != scope.id() || !is_agent_file_link(&url, local) {
        return None;
    }
    let reveal = local && rev.is_none();
    let links = Links::Agent {
        folder: folder.clone(),
        rev,
    };
    let (s, u) = (scope, url.clone());
    let open =
        item("link.open", "Open").on_click(move |w, cx| open_link(&s, &links, chat, &u, w, cx));
    let all = menu().item(open);
    if !reveal {
        return Some(all);
    }
    let reveal = item("link.reveal", super::REVEAL_LABEL)
        .on_click(move |_, cx| reveal_agent_link(&url, &folder, cx).detach());
    Some(all.item(reveal))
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
    let local = scope.id().is_local();
    let file = match links {
        Links::Agent { folder, rev } => {
            if let Some(menu) = agent_link_menu(
                scope.clone(),
                folder.clone(),
                rev.clone(),
                chat,
                url.to_owned(),
                cx,
            ) {
                show_menu(menu, pos, window, cx);
            }
            return;
        }
        Links::Loose { path } => {
            let Some(file) = loose_path(url, path) else {
                return;
            };
            Some(file)
        }
        Links::Repo { repo, rev, path } => {
            if Workspace::get(cx).scope().id() != scope.id() || url.is_empty() || has_scheme(url) {
                return;
            }
            let Some(rel) = repo_path(url, path) else {
                return;
            };
            rev.is_none()
                .then(|| PathBuf::from(crate::util::checkout_path(repo, &rel)))
        }
        Links::Forge { .. } => return,
    };
    let (s, l, u) = (scope.clone(), links.clone(), url.to_owned());
    let open = item("link.open", "Open").on_click(move |w, cx| open_link(&s, &l, chat, &u, w, cx));
    let mut all = menu().item(open);
    if let Some(file) = file.filter(|_| local) {
        let reveal = item("link.reveal", super::REVEAL_LABEL);
        all = all.item(reveal.on_click(super::reveal_menu_item(file)));
    }
    show_menu(all, pos, window, cx);
}

/// First non-web, non-anchor file link URL in `links`, in document order.
pub(crate) fn first_agent_file_link(links: &[String], local: bool) -> Option<&str> {
    links
        .iter()
        .map(String::as_str)
        .find(|url| is_agent_file_link(url, local))
}

/// Where an image loads from: a data or https URL, or a path in the repo; None when it does not.
fn image_url(links: &Links, url: &str) -> Option<String> {
    match links {
        Links::Agent { .. } => None,
        Links::Repo { path, .. } if !has_scheme(url) => repo_path(url, path),
        Links::Repo { .. } => is_safe_image(url).then(|| url.into()),
        Links::Loose { path } => {
            (is_safe_image(url) || loose_image_path(url, path).is_some()).then(|| url.into())
        }
        Links::Forge {
            project_url,
            gitlab,
            ..
        } => {
            let url = resolve_url(url, links);
            let upload = format!("{}/uploads/", project_url.trim_end_matches('/'));
            (is_safe_image(&url) && !(*gitlab && url.starts_with(&upload))).then_some(url)
        }
    }
}

enum AgentFile {
    Repo(Location),
    External(PathBuf),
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
    let bytes = percent_decode(url);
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

fn remote_agent_path(url: &str) -> Option<(String, Option<u32>)> {
    let (url, line) = policy::split_agent_line(url);
    if url.is_empty() {
        return None;
    }
    let path = if url
        .get(..5)
        .is_some_and(|s| s.eq_ignore_ascii_case("file:"))
    {
        let links::LinkTarget::File(path) = links::policy_on(url, None, true).ok()? else {
            return None;
        };
        path.into_os_string().into_string().ok()?
    } else {
        let bytes = percent_decode(url);
        if bytes.is_empty() || bytes.contains(&0) {
            return None;
        }
        let path = String::from_utf8(bytes).ok()?;
        if network_path(path.as_bytes()) || (has_scheme(url) && !any_path::is_drive(&path)) {
            return None;
        }
        path
    };
    Some((path, line))
}

fn remote_review_path(folder: &str, path: &str) -> Option<String> {
    if any_path::is_absolute(path) || any_path::home_tail(path).is_some() {
        return None;
    }
    let mut parts = Vec::new();
    let split: Vec<_> = if any_path::is_windows(folder) {
        path.split(['/', '\\']).collect()
    } else {
        path.split('/').collect()
    };
    for part in split {
        match part {
            "" | "." => {}
            ".." if parts.pop().is_some() => {}
            ".." => return None,
            name => parts.push(name),
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

fn remote_agent_candidates(folder: &str, path: &str, cx: &App) -> Vec<PathBuf> {
    if any_path::is_absolute(path) || any_path::home_tail(path).is_some() {
        return vec![PathBuf::from(path)];
    }
    let mut clean = path;
    while let Some(rest) = clean
        .strip_prefix("./")
        .or_else(|| clean.strip_prefix(r".\"))
    {
        clean = rest;
    }
    let mut out = Vec::new();
    let mut push = |p: String| {
        let p = PathBuf::from(p);
        if !out.contains(&p) {
            out.push(p);
        }
    };
    push(any_path::join(folder, clean));
    let w = Workspace::get(cx);
    let clean_slash = clean.replace('\\', "/");
    for r in w.session_repos().iter().chain(w.repos()) {
        let check = if any_path::is_windows(&r.path) {
            clean_slash.as_str()
        } else {
            clean
        };
        if let Some(rest) = any_path::inside(check, &r.name).filter(|s| !s.is_empty()) {
            push(any_path::join(&r.path, rest));
        }
        let base = any_path::base_name(&r.path);
        if let Some(rest) = any_path::inside(check, base).filter(|s| !s.is_empty()) {
            push(any_path::join(&r.path, rest));
        }
    }
    for r in w.session_repos() {
        push(any_path::join(&r.path, clean));
        let parent = any_path::dir_name(&r.path);
        if !parent.is_empty() {
            push(any_path::join(parent, clean));
        }
    }
    for r in w.repos() {
        push(any_path::join(&r.path, clean));
    }
    out
}

fn agent_path(url: &str) -> Option<(PathBuf, Option<u32>)> {
    let (url, line) = policy::split_agent_line(url);
    Some((local_path(url)?, line))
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
    agent_file_in(url, folder, &named, review, os::home_dir().as_deref())
}

fn agent_file_in(
    url: &str,
    folder: &Path,
    repos: &[(Option<String>, String)],
    review: Option<(&AppState, &str)>,
    home: Option<&Path>,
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
    let in_home = path.to_str().and_then(any_path::home_tail);
    if in_home.is_none()
        && let Some((core, rev)) = review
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

    let direct = match in_home {
        Some(Some(rest)) => {
            let Some(home) = home else {
                return Err(Error::Other(format!(
                    "{}: home folder not found",
                    path.display()
                )));
            };
            home.join(rest)
        }
        Some(None) => return Ok(None),
        None => folder.join(&path),
    };
    if network_path(direct.as_os_str().as_encoded_bytes()) {
        return Ok(None);
    }
    #[cfg(windows)]
    if unsafe_windows_path(&direct) {
        return Ok(None);
    }
    let real = match os::canonical(&direct) {
        Ok(real) => real,
        Err(e) if in_home.is_none() => match resolve_in_repos(&path, repos) {
            Some(real) => real,
            None => return Err(Error::Other(format!("{}: {e}", direct.display()))),
        },
        Err(e) => return Err(Error::Other(format!("{}: {e}", direct.display()))),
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
        .filter(|_| origin.0.is_local())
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
            core.home_dir().as_deref(),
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
                        crate::util::outside(path, links::open_file, cx)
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
    let core = kernel::core(cx).clone();
    let job = blocking::run(cx, move || {
        let home = core.home_dir();
        agent_file_in(&url, &folder, &repos, None, home.as_deref())
    });
    kernel::spawn(cx, async move |cx| {
        let result = job.await;
        let reveal = cx.update(|cx| {
            let current = Workspace::get(cx);
            if (current.scope().id(), current.session_id()) != (&origin.0, origin.1.as_str()) {
                return None;
            }
            match result {
                Ok(Some(AgentFile::Repo(loc))) => {
                    let path = PathBuf::from(crate::util::checkout_path(&loc.repo, &loc.path));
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
    kernel::activity::notify(
        Notice {
            level: Level::Error,
            title: "Could not open file link".into(),
            body: Some(error.to_string()),
            ..Notice::default()
        },
        cx,
    );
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
    let path = joined.path().strip_prefix('/')?.trim_end_matches('/');
    let path = String::from_utf8(percent_decode(path)).ok()?;
    let relative = Path::new(&path)
        .components()
        .all(|part| matches!(part, Component::Normal(name) if name != ".git"));
    (!path.is_empty() && !network_path(path.as_bytes()) && relative).then_some(path)
}

fn loose_path(url: &str, from: &Path) -> Option<PathBuf> {
    if url.is_empty() || has_scheme(url) || network_path(url.as_bytes()) {
        return None;
    }
    let from = from.to_str()?;
    if network_path(from.as_bytes()) {
        return None;
    }
    let (root, tail, win) = if any_path::is_drive(from) {
        (&from[..3], &from[3..], true)
    } else {
        ("/", from.strip_prefix('/')?, false)
    };
    let mut base = Url::parse("file:///").ok()?;
    let mut segs = base.path_segments_mut().ok()?;
    segs.pop_if_empty();
    if win {
        segs.extend(tail.split(['/', '\\']));
    } else {
        segs.extend(tail.split('/'));
    }
    drop(segs);
    let joined = base.join(url).ok()?;
    if joined.has_host() {
        return None;
    }
    let rel = joined.path().strip_prefix('/')?;
    let bytes = percent_decode(rel);
    if bytes.contains(&0) {
        return None;
    }
    let rel = String::from_utf8(bytes).ok()?;
    if any_path::is_absolute(&rel) || rel.starts_with('\\') || network_path(rel.as_bytes()) {
        return None;
    }
    let path = any_path::join(root, &rel);
    (!network_path(path.as_bytes())).then(|| PathBuf::from(path))
}

fn loose_image_path(url: &str, from: &Path) -> Option<String> {
    let target = loose_path(url, from)?;
    let root = any_path::dir_name(from.to_str()?);
    any_path::inside_slashed(target.to_str()?, root).filter(|s| !s.is_empty())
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
mod tests;
