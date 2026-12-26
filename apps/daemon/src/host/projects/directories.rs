//! Live folder pages reveal only currently authorized directory choices.
use super::{
    ActorSession, Owner, PublicFailure, checked_limit, decode_cursor, encode_cursor, invalid,
};
use milkdrift_authority::AuthorityOperation;
use milkdrift_control_protocol::projects::{ProjectDirectoryDto, ProjectDirectoryPageDto};
use std::path::Path;

impl Owner {
    pub(super) fn project_directories(
        &self,
        session: &ActorSession,
        parent: Option<&str>,
        cursor: Option<&str>,
        limit: u16,
    ) -> Result<ProjectDirectoryPageDto, PublicFailure> {
        checked_limit(limit)?;
        self.authorize(
            session,
            AuthorityOperation::InspectProject,
            milkdrift_authority::RequestedResourceFacts::empty(),
            "projects:directories",
        )?;
        let Some(parent) = parent else {
            let mut items = Vec::new();
            for scope in &session.grant.resources().filesystem {
                if let Ok(root) = self.capture_project(
                    session,
                    Path::new(scope.root()),
                    AuthorityOperation::InspectProject,
                    false,
                ) {
                    if self.dedicated_project_folder(&root).is_err() {
                        continue;
                    }
                    let path = root.requested.to_string_lossy().into_owned();
                    items.push(ProjectDirectoryDto {
                        name: root
                            .requested
                            .file_name()
                            .map_or_else(|| path.clone(), |s| s.to_string_lossy().into_owned()),
                        path,
                    });
                }
            }
            items.sort_by(|a, b| a.path.cmp(&b.path));
            items.dedup_by(|a, b| a.path == b.path);
            let feed = format!("project-directory-roots:{}", self.host_id);
            let start = decode_cursor(session, &feed, cursor)?
                .map(|value| {
                    value
                        .parse::<usize>()
                        .map_err(|_| invalid("invalid root continuation"))
                })
                .transpose()?
                .unwrap_or(0);
            if start > items.len() {
                return Err(invalid("root choices changed; refresh the chooser"));
            }
            let end = start
                .checked_add(usize::from(limit))
                .ok_or_else(|| invalid("root page overflow"))?
                .min(items.len());
            let next_cursor = (end < items.len())
                .then(|| encode_cursor(session, &feed, &end.to_string()))
                .transpose()?;
            let items = items
                .into_iter()
                .skip(start)
                .take(usize::from(limit))
                .collect();
            return Ok(ProjectDirectoryPageDto {
                parent: None,
                items,
                next_cursor,
            });
        };
        let root = self.capture_project(
            session,
            Path::new(parent),
            AuthorityOperation::InspectProject,
            false,
        )?;
        self.dedicated_project_folder(&root)?;
        let query = serde_json::to_vec(&(parent, &root.identity))
            .map_err(|_| invalid("invalid folder choice"))?;
        let feed = format!(
            "project-directories:{}:{}",
            self.host_id,
            blake3::hash(&query)
        );
        let start = decode_cursor(session, &feed, cursor)?
            .map(|v| {
                v.parse::<usize>()
                    .map_err(|_| invalid("invalid folder continuation"))
            })
            .transpose()?
            .unwrap_or(0);
        let entries =
            std::fs::read_dir(&root.physical).map_err(|_| invalid("this folder cannot be read"))?;
        let mut items = Vec::new();
        let mut next_cursor = None;
        // Never encode a raw directory offset or create a next page for a hidden sibling.
        // A live listing can change order. Cap the entire scan, including skipped entries.
        let mut visible = 0;
        for (index, entry) in entries.enumerate() {
            if index >= 1024 {
                return Err(invalid(
                    "This directory is too large to browse. Enter the absolute path of a permitted folder.",
                ));
            }
            let entry =
                entry.map_err(|_| invalid("This directory cannot be listed completely."))?;
            let path = root.requested.join(entry.file_name());
            let Ok(child) =
                self.capture_project(session, &path, AuthorityOperation::InspectProject, false)
            else {
                continue;
            };
            if self.dedicated_project_folder(&child).is_err() {
                continue;
            }
            if visible < start {
                visible += 1;
                continue;
            }
            if items.len() == usize::from(limit) {
                next_cursor = Some(encode_cursor(session, &feed, &visible.to_string())?);
                break;
            }
            visible += 1;
            // A symlink to another allowed folder is visible, but gets its actual identity
            // at attachment; a symlink outside current authority is filtered above.
            items.push(ProjectDirectoryDto {
                path: path.to_string_lossy().into_owned(),
                name: entry.file_name().to_string_lossy().into_owned(),
            });
        }
        super::revalidate(&root)?;
        if visible < start {
            return Err(invalid("Folder choices changed. Refresh the chooser."));
        }
        Ok(ProjectDirectoryPageDto {
            parent: Some(parent.into()),
            items,
            next_cursor,
        })
    }
}
