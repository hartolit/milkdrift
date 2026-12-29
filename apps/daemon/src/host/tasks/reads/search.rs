//! Discovery is live and stateless. The signed cursor is the only continuation.
//! Leaving a search behind can cost at most the page already dispatched.
use super::{ActorSession, Owner, PublicFailure, content::ResultReads, failure};
use milkdrift_authority::{AuthorityOperation, RequestedResourceFacts};
use milkdrift_blueprint::{TaskId, WorkflowId};
use milkdrift_control_protocol::{
    Cursor,
    tasks::{WorkflowPageDto, WorkflowSearchMatchDto, WorkflowSummaryDto},
};
use milkdrift_persistence::WorkflowStore;
use milkdrift_runtime::TaskSelection;

#[derive(Default)]
struct SearchWork {
    rows: usize,
    reads: ResultReads,
}

impl SearchWork {
    const ROW_LIMIT: usize = 50;

    // One result remains indivisible for sibling access checks, UTF-8 and
    // matches spanning outputs. Start it only below the thresholds. Even a
    // maximum-size result can finish, with less than 4 MiB read in a turn.
    // Tiny publications still require independent verified and audited reads.
    fn result_limit(&self) -> bool {
        self.reads.text_bytes >= milkdrift_blueprint::MAX_TASK_OUTPUT_BYTES
            || self.reads.ranges >= 8
    }

    fn exhausted(&self) -> bool {
        self.rows >= Self::ROW_LIMIT || self.result_limit()
    }
}

struct SearchPosition {
    workflow: WorkflowId,
    task: Option<TaskId>,
}

impl SearchPosition {
    // Both IDs allow 128 ASCII bytes and neither allows spaces. Padding just the
    // workflow fits both in a 256-byte signed key while keeping a completed
    // workflow's ordinary, unpadded key distinct.
    const WORKFLOW_WIDTH: usize = 128;

    fn key(&self) -> String {
        match &self.task {
            None => self.workflow.to_string(),
            Some(task) => format!(
                "{:<width$}{task}",
                self.workflow.as_str(),
                width = Self::WORKFLOW_WIDTH
            ),
        }
    }

    fn parse(key: &str) -> Result<Self, PublicFailure> {
        if key.len() <= Self::WORKFLOW_WIDTH {
            return Ok(Self {
                workflow: WorkflowId::new(key).map_err(failure)?,
                task: None,
            });
        }
        let (workflow, task) = key
            .split_at_checked(Self::WORKFLOW_WIDTH)
            .ok_or_else(|| failure("invalid workflow search cursor"))?;
        Ok(Self {
            workflow: WorkflowId::new(workflow.trim_end_matches(' ')).map_err(failure)?,
            task: Some(TaskId::new(task).map_err(failure)?),
        })
    }
}

enum TaskSearch {
    Match(WorkflowSearchMatchDto),
    NoMatch,
    Continue(TaskId),
}

impl Owner {
    pub(in crate::host) fn task_workflows(
        &self,
        session: &ActorSession,
        search: &str,
        cursor: Option<&str>,
        limit: u16,
        project_id: Option<&str>,
        earlier: bool,
    ) -> Result<WorkflowPageDto, PublicFailure> {
        if !(1..=200).contains(&limit) || search.len() > 256 {
            return Err(failure("page bounds or search are invalid"));
        }
        if !session
            .grant
            .operations()
            .contains(&AuthorityOperation::InspectRun)
        {
            return Err(crate::host::read_model::unauthorized());
        }
        if earlier && project_id.is_some() {
            return Err(failure("choose a project or earlier workflows"));
        }
        if let Some(project) = project_id {
            self.authorized_project(session, project, AuthorityOperation::InspectProject)?;
        }
        let query = serde_json::to_vec(&(search, project_id, earlier)).map_err(failure)?;
        let feed = format!("tasks:{}:{}", self.host_id, blake3::hash(&query));
        let binding = session.cursor_binding(&feed);
        let mut position = cursor
            .map(|cursor| {
                let cursor: Cursor =
                    serde_json::from_value(serde_json::Value::String(cursor.into()))
                        .map_err(failure)?;
                let key = cursor
                    .key_for_bound(&feed, &binding, session.cursor_key())
                    .map_err(failure)?;
                SearchPosition::parse(&key)
            })
            .transpose()?;
        // Pages are live. Recheck the current header and scope of an unfinished
        // workflow before scanning later identities, pinning reads to that header.
        let mut resume = match &position {
            Some(position) if position.task.is_some() => Some(
                self.store
                    .workflow_header(&position.workflow)
                    .map_err(failure)?
                    .ok_or_else(crate::host::read_model::not_found)?,
            ),
            _ => None,
        };
        let mut work = SearchWork::default();
        let mut items = Vec::new();
        let search = search.to_lowercase();
        let mut next_cursor = None;
        let mut exhausted = false;
        let mut page_bytes = 0;
        'pages: for _ in 0..20 {
            let page = self
                .store
                .workflow_headers(
                    position.as_ref().map(|pos| pos.workflow.as_str()),
                    200 - u16::from(resume.is_some()),
                )
                .map_err(failure)?;
            for snapshot in resume.take().into_iter().chain(page.items) {
                if work.exhausted() || items.len() == usize::from(limit) {
                    break 'pages;
                }
                let previous = position.replace(SearchPosition {
                    workflow: snapshot.workflow.clone(),
                    task: None,
                });
                let mut resources = RequestedResourceFacts::empty();
                resources.workflow = Some(snapshot.workflow.clone());
                resources.run = Some(
                    milkdrift_workspace::RunId::new(snapshot.workflow.as_str()).map_err(failure)?,
                );
                if !self
                    .evaluate_authority(
                        session,
                        AuthorityOperation::InspectRun,
                        resources,
                        "task:list",
                    )?
                    .is_allowed()
                {
                    continue;
                }
                let association = self.visible_project(session, &snapshot.workflow)?;
                if (earlier && association.is_some())
                    || project_id.is_some_and(|id| association.as_deref() != Some(id))
                {
                    continue;
                }
                let title_matches = search.is_empty()
                    || snapshot.title.to_lowercase().contains(&search)
                    || snapshot.description.to_lowercase().contains(&search);

                let search_match = if title_matches {
                    None
                } else {
                    let after = previous.as_ref().and_then(|pos| pos.task.as_ref());
                    match self
                        .search_workflow_tasks(session, &snapshot, &search, after, &mut work)?
                    {
                        TaskSearch::Match(found) => Some(found),
                        TaskSearch::NoMatch => continue,
                        TaskSearch::Continue(task) => {
                            position = Some(SearchPosition {
                                workflow: snapshot.workflow,
                                task: Some(task),
                            });
                            break 'pages;
                        }
                    }
                };
                let summary = workflow_summary(snapshot, association, search_match);
                let bytes = serde_json::to_vec(&summary).map_err(failure)?.len();
                if page_bytes + bytes > 900_000 && !items.is_empty() {
                    position = previous;
                    break 'pages;
                }
                page_bytes += bytes;
                items.push(summary);
            }
            if page.next.is_none() {
                exhausted = true;
                break;
            }
            if work.exhausted() || items.len() == usize::from(limit) {
                break;
            }
        }
        if !exhausted && let Some(position) = position {
            // The grant digest is also a stable canonical digest for this disclosure decision.
            next_cursor = Some(
                serde_json::to_value(
                    Cursor::new_bound_key(
                        &feed,
                        &position.key(),
                        binding.clone(),
                        &binding.grant_digest,
                        session.cursor_key(),
                    )
                    .map_err(failure)?,
                )
                .map_err(failure)?
                .as_str()
                .ok_or_else(|| failure("cursor encoding failed"))?
                .to_owned(),
            );
        }
        Ok(WorkflowPageDto {
            items,
            next_cursor,
            truncated: !exhausted,
        })
    }

    fn search_workflow_tasks(
        &self,
        session: &ActorSession,
        header: &milkdrift_persistence::WorkflowHeader,
        search: &str,
        after: Option<&TaskId>,
        work: &mut SearchWork,
    ) -> Result<TaskSearch, PublicFailure> {
        // Avoid decoding a whole page again on each continuation through
        // large results. Grow the window for rows without artifact reads.
        let mut window = 2;
        let mut after = after.cloned();
        loop {
            let limit = window.min(SearchWork::ROW_LIMIT - work.rows);
            let rows = self.task_rows(
                session,
                &header.workflow,
                Some(header.generation),
                TaskSelection::Page {
                    after: after.as_ref(),
                    limit: u16::try_from(limit).map_err(failure)?,
                },
            )?;
            // Charge every decoded row, but resume after the last row actually
            // searched. An early match completes the whole workflow.
            work.rows += rows.tasks.len();
            let mut tasks = rows.tasks.values().peekable();
            while let Some(task) = tasks.next() {
                let metadata = task.definition.title.to_lowercase().contains(search)
                    || task.definition.description.to_lowercase().contains(search);
                if metadata || self.search_task_text(session, task, search, &mut work.reads)? {
                    return Ok(TaskSearch::Match(WorkflowSearchMatchDto {
                        task_id: task.id.to_string(),
                        title: task.definition.title.clone(),
                        result: !metadata,
                    }));
                }
                if work.result_limit() && tasks.peek().is_some() {
                    return Ok(TaskSearch::Continue(task.id.clone()));
                }
            }
            let Some(last) = rows.next else {
                return Ok(TaskSearch::NoMatch);
            };
            if work.exhausted() || rows.tasks.len() < limit {
                return Ok(TaskSearch::Continue(last));
            }
            after = Some(last);
            window = if work.reads.ranges == 0 { limit * 2 } else { 2 };
        }
    }
}

fn workflow_summary(
    header: milkdrift_persistence::WorkflowHeader,
    project_id: Option<String>,
    search_match: Option<WorkflowSearchMatchDto>,
) -> WorkflowSummaryDto {
    WorkflowSummaryDto {
        search_match,
        project_id,
        id: header.workflow.to_string(),
        title: header.title,
        description: header.description,
        generation: header.generation,
        state: header.activity.state,
        created_at: header.activity.created_at,
        updated_at: header.updated_at.get(),
        task_count: header.activity.task_count,
        expired_tasks: header.activity.expired_tasks,
    }
}

#[cfg(test)]
mod tests {
    use super::{PublicFailure, SearchPosition, TaskId, WorkflowId, failure};

    #[test]
    fn workflow_search_keys_distinguish_complete_and_partial_positions() -> Result<(), PublicFailure>
    {
        for id in ["w".to_owned(), "w".repeat(128)] {
            let workflow = WorkflowId::new(&id).map_err(failure)?;
            let complete = SearchPosition::parse(&id)?;
            assert_eq!(complete.workflow, workflow);
            assert!(complete.task.is_none());
            assert_eq!(complete.key(), id);
            for task in ["t".to_owned(), "t".repeat(128)] {
                let position = SearchPosition {
                    workflow: workflow.clone(),
                    task: Some(TaskId::new(&task).map_err(failure)?),
                };
                let key = position.key();
                assert_eq!(key.len(), 128 + task.len());
                let parsed = SearchPosition::parse(&key)?;
                assert_eq!(parsed.workflow, workflow);
                assert_eq!(parsed.task, position.task);
            }
        }
        Ok(())
    }

    #[test]
    fn invalid_workflow_search_positions_are_refused() {
        for invalid in [
            String::new(),
            format!("{:<128}", "w"),
            format!("{:<128}t", ""),
            format!("{:<128}t", "w x"),
            format!("{:<128}!bad", "w"),
            format!("{:<128}{}", "w", "t".repeat(129)),
            format!("{}雪", "w".repeat(127)),
        ] {
            assert!(SearchPosition::parse(&invalid).is_err());
        }
    }
}
