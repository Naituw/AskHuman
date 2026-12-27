//! Resolve one tapped link or visible image in a pending Markdown document. Request assembly never scans attachments for links.
use super::{crypto, wire, Actor};
use crate::ios::views::{asset_for, mime_for, project_document, AssetSource};
use crate::models::FileAttachment;
use std::path::Path;

type Resolved = Result<(wire::AssetRef, AssetSource), &'static str>;

fn resolve_link(
    project: &Path,
    parent: &AssetSource,
    direct: bool,
    key: &str,
    image: bool,
) -> Resolved {
    let (root, document) = project_document(project, parent, direct)?;
    // Only the version the phone saw may grant access to another file.
    if document.metadata().map_err(|_| "notFound")?.len() != parent.size {
        return Err("changed");
    }
    let text = std::fs::read_to_string(&document).map_err(|_| "notFound")?;
    if parent.sha256.as_deref() != Some(&crypto::sha256_hex(text.as_bytes())) {
        return Err("changed");
    }
    let link = crate::inline_links::extract_markdown_links(&text)
        .find(|link| link.is_image == image && link.ref_key == key)
        .ok_or("notFound")?;
    let destination = Path::new(&link.canonical);
    if link.canonical.starts_with("//")
        || link.canonical.starts_with(['~', '\\'])
        // A native absolute drive path has a colon too. Drive-relative paths and URLs stay out.
        || (destination.is_relative() && link.canonical.split('/').next().unwrap().contains(':'))
    {
        return Err("outsideProject");
    }
    // Joining an absolute path replaces the base. Never retry a relative path at the project root.
    let path = document
        .parent()
        .ok_or("notFound")?
        .join(destination)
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
    if image && !file.is_image {
        return Err("notFound");
    }
    let (mut asset, source) = asset_for(&file, image);
    let source = source.ok_or("tooLarge")?;
    if source.sha256.is_none() || (image && asset.thumb.is_none()) {
        return Err("unreadable");
    }
    asset.project_file_links = source.mime == "text/markdown";
    Ok((asset, source))
}

impl Actor {
    pub(super) fn on_asset_link_get(&mut self, phone: &str, get: wire::AssetLinkGet) {
        let mut answer = wire::AssetLink {
            req_id: get.req_id,
            asset: None,
            reason: None,
        };
        let parent = self.requests.pending.iter().find_map(|p| {
            let ask = p.view.ask.as_ref()?;
            let asset = p.assets.iter().find(|a| a.asset_id == get.asset_id)?;
            // The asset registry also holds inline files and documents opened by earlier taps.
            let direct = ask
                .message
                .files
                .iter()
                .any(|file| file.asset_id == get.asset_id && file.project_file_links);
            Some((
                p.view.id.clone(),
                p.view.project.key.clone(),
                asset.clone(),
                direct,
            ))
        });
        let Some((id, project, parent, direct)) = parent else {
            answer.reason = Some("expired".into());
            self.send(phone, &answer);
            return;
        };
        let phone = phone.to_owned();
        self.spawn_then(
            async move {
                tokio::task::spawn_blocking(move || {
                    resolve_link(
                        Path::new(&project),
                        &parent,
                        direct,
                        &get.ref_key,
                        get.image,
                    )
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
