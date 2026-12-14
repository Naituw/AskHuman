//! Resolve a single tap in a pending Markdown attachment. Request assembly never scans attachments for links.
use super::{crypto, wire, Actor};
use crate::ios::views::{asset_for, mime_for, AssetSource};
use crate::models::FileAttachment;
use std::path::Path;

type Resolved = Result<(wire::AssetRef, AssetSource), &'static str>;

fn resolve_link(project: &Path, parent: &AssetSource, key: &str) -> Resolved {
    if !project.is_absolute() || parent.mime != "text/markdown" {
        return Err("outsideProject");
    }
    let root = project.canonicalize().map_err(|_| "outsideProject")?;
    let document = parent.path.canonicalize().map_err(|_| "notFound")?;
    if root.parent().is_none() || !document.starts_with(&root) {
        return Err("outsideProject");
    }
    // Only the version the phone saw may grant access to another file.
    if document.metadata().map_err(|_| "notFound")?.len() != parent.size {
        return Err("changed");
    }
    let text = std::fs::read_to_string(&document).map_err(|_| "notFound")?;
    if parent.sha256.as_deref() != Some(&crypto::sha256_hex(text.as_bytes())) {
        return Err("changed");
    }
    let link = crate::inline_links::extract_markdown_links(&text)
        .find(|link| !link.is_image && link.ref_key == key)
        .ok_or("notFound")?;
    let relative = Path::new(&link.canonical);
    if relative.is_absolute()
        || link.canonical.starts_with(['~', '\\'])
        || link
            .canonical
            .split('/')
            .next()
            .is_some_and(|s| s.contains(':'))
    {
        return Err("outsideProject");
    }
    let path = document
        .parent()
        .ok_or("notFound")?
        .join(relative)
        .canonicalize()
        .map_err(|_| "notFound")?;
    // Check the final path so relative links may walk up within the project, but not follow symlinks out.
    if !path.starts_with(&root) {
        return Err("outsideProject");
    }
    let meta = path.metadata().map_err(|_| "notFound")?;
    if meta.is_dir() {
        return Err("directory");
    }
    if !meta.is_file() {
        return Err("notFound");
    }
    let name = path
        .file_name()
        .ok_or("notFound")?
        .to_string_lossy()
        .into_owned();
    let file = FileAttachment {
        path: path.to_string_lossy().into_owned(),
        size: meta.len(),
        is_image: mime_for(&name).starts_with("image/"),
        name,
    };
    let (asset, source) = asset_for(&file, false);
    let source = source.ok_or("tooLarge")?;
    if source.sha256.is_none() {
        return Err("unreadable");
    }
    Ok((asset, source))
}

impl Actor {
    pub(super) fn on_asset_link_get(&mut self, phone: &str, get: wire::AssetLinkGet) {
        let mut answer = wire::AssetLink {
            req_id: get.req_id,
            asset: None,
            reason: None,
        };
        let parent = self
            .requests
            .pending
            .iter()
            .filter(|p| p.view.ask.is_some())
            .find_map(|p| {
                let asset = p.assets.iter().find(|a| a.asset_id == get.asset_id)?;
                Some((p.view.id.clone(), p.view.project.key.clone(), asset.clone()))
            });
        let Some((id, project, parent)) = parent else {
            answer.reason = Some("expired".into());
            self.send(phone, &answer);
            return;
        };
        let phone = phone.to_owned();
        self.spawn_then(
            async move {
                tokio::task::spawn_blocking(move || {
                    resolve_link(Path::new(&project), &parent, &get.ref_key)
                })
                .await
                .unwrap()
            },
            move |actor, result| {
                match (actor.requests.find_mut(&id), result) {
                    (None, _) => answer.reason = Some("expired".into()),
                    (_, Err(reason)) => answer.reason = Some(reason.into()),
                    (Some(pending), Ok((mut asset, source))) => {
                        if let Some(known) = pending
                            .assets
                            .iter()
                            .find(|a| a.path == source.path && a.sha256 == source.sha256)
                        {
                            asset.asset_id.clone_from(&known.asset_id);
                        } else {
                            pending.assets.push(source);
                        }
                        answer.asset = Some(asset);
                    }
                }
                actor.send(&phone, &answer);
            },
        );
    }
}
