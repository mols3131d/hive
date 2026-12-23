//! One file becomes one typed request. Never reopen an editor's path
//! between deciding which operation is permitted and hashing the input.
use std::path::Path;

use crate::cli::{
    AgentRole, ArtifactCreateArgs, ArtifactUpdateArgs, IssueCreateArgs, IssueUpdateArgs,
    WriteReview, draft::Record,
};
use crate::dolt::{
    DoltSuccess,
    artifact::{self, linked},
    issue_create, issue_update,
    writes::invalid,
};
use crate::error::{ErrorCode, HiveError};

use super::{
    Context,
    files::{Draft, Relation},
};

pub(super) enum Mode<'a> {
    Preview,
    Apply(Option<&'a Path>),
}

impl Draft {
    pub(super) fn authorize(&self, role: Option<AgentRole>) -> Result<(), HiveError> {
        if self.writes_issue() && role.is_some_and(|role| !role.issue_write()) {
            return Err(HiveError::new(
                ErrorCode::Unauthorized,
                "This draft requires Issue write permission.",
            ));
        }
        Ok(())
    }

    pub(super) fn request(
        &self,
        ctx: &Context<'_>,
        actor: &str,
        path: &str,
        mode: Mode<'_>,
    ) -> Result<DoltSuccess, HiveError> {
        self.validate(ctx.workspace.workspace_id(), ctx.area)?;
        self.authorize(ctx.role)?;
        let changes = self.changes();
        if changes.is_empty() {
            return Err(invalid("The draft has no changes."));
        }
        let h = &self.header;
        let review = Box::new(WriteReview {
            role: ctx.role,
            draft_preview: matches!(mode, Mode::Preview),
            evidence_file: match mode {
                Mode::Apply(Some(path)) => Some(path.to_owned()),
                _ => None,
            },
            ..Default::default()
        });
        let area = ctx.area;
        let workspace = ctx.workspace;
        let target = ctx.target;
        let request_id = h.request_id.clone();
        let base = h.base.as_ref();
        let criteria = &h.acceptance_criteria;
        let if_match = |base: &super::files::Base| format!("{}={}", base.id, base.revision);

        match (h.record, base) {
            (Record::Issue, None) => {
                let args = IssueCreateArgs {
                    area: h.area_id.clone(),
                    kind: h.kind.clone(),
                    title: h.title.clone(),
                    actor: actor.into(),
                    request_id,
                    file: None,
                    review,
                    target: Default::default(),
                };
                issue_create::write_content(workspace, target, &args, area, || {
                    Ok((Some(self.body.clone()), criteria.clone()))
                })
            }
            (Record::Issue, Some(base)) => {
                let args = IssueUpdateArgs {
                    issue: base.id.clone(),
                    area: h.area_id.clone(),
                    title: changes.contains(&"title").then(|| h.title.clone()),
                    file: None,
                    acceptance_file: None,
                    priority: None,
                    hold: None,
                    clear_hold: false,
                    actor: actor.into(),
                    if_match: if_match(base),
                    request_id,
                    review,
                    target: Default::default(),
                };
                issue_update::write_content(workspace, target, &args, area, || {
                    Ok((
                        changes.contains(&"body").then(|| self.body.clone()),
                        criteria
                            .clone()
                            .filter(|_| changes.contains(&"acceptance_criteria")),
                    ))
                })
            }
            (Record::Artifact, _)
                if let Some(link) = &h.link
                    && (link.relation == Relation::Issue
                        || (base.is_some() && self.adds_link())) =>
            {
                linked::Input {
                    link: linked::Link {
                        area_id: area.to_owned(),
                        issue_id: (link.relation == Relation::Issue).then(|| link.id.clone()),
                        expected_target_revision: link.revision.clone(),
                        artifact_id: base.map(|b| b.id.clone()),
                        expected_artifact_revision: base.map(|b| b.revision.clone()),
                    },
                    actor,
                    request: &request_id,
                    kind: &h.kind,
                    title: &h.title,
                    body: &self.body,
                }
                .write(workspace, target, &review)
            }
            (Record::Artifact, None) => {
                let args = ArtifactCreateArgs {
                    area: h.link.as_ref().map(|link| link.id.clone()),
                    if_match: h.link.as_ref().and_then(|link| {
                        link.revision.as_ref().map(|r| format!("{}={r}", link.id))
                    }),
                    kind: h.kind.clone(),
                    title: h.title.clone(),
                    file: path.into(),
                    actor: actor.into(),
                    request_id,
                    review,
                    delegation_source: None,
                    target: Default::default(),
                };
                artifact::create::write_content(
                    workspace,
                    target,
                    &args,
                    args.area.as_deref(),
                    || Ok(self.body.clone()),
                )
            }
            (Record::Artifact, Some(base)) => {
                let args = ArtifactUpdateArgs {
                    id: base.id.clone(),
                    area: h.link.as_ref().map(|link| link.id.clone()),
                    if_match: if_match(base),
                    file: path.into(),
                    actor: actor.into(),
                    request_id,
                    review,
                    target: Default::default(),
                };
                artifact::update::write_content(
                    workspace,
                    target,
                    &args,
                    args.area.as_deref(),
                    || Ok(self.body.clone()),
                )
            }
        }
    }
}
