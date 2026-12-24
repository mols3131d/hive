//! One file becomes one typed request. Never reopen an editor's path
//! between deciding which operation is permitted and hashing the input.
use std::path::Path;

use crate::cli::{AgentRole, WriteReview, draft::Record};
use crate::dolt::{
    DoltSuccess,
    artifact::{self, linked},
    issue_create, issue_update,
    writes::{TextInput, invalid},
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
        mode: Mode<'_>,
    ) -> Result<DoltSuccess, HiveError> {
        self.validate(ctx.workspace.workspace_id(), ctx.area)?;
        self.authorize(ctx.role)?;
        let changes = self.changes();
        if changes.is_empty() {
            return Err(invalid("The draft has no changes."));
        }
        let h = &self.header;
        let review = WriteReview {
            role: ctx.role,
            draft_preview: matches!(mode, Mode::Preview),
            evidence_file: match mode {
                Mode::Apply(Some(path)) => Some(path.to_owned()),
                _ => None,
            },
            ..Default::default()
        };
        let area = ctx.area;
        let workspace = ctx.workspace;
        let target = ctx.target;
        let request_id = h.request_id.as_str();
        let base = h.base.as_ref();
        let criteria = h.acceptance_criteria.as_deref();
        let body = TextInput::Draft(&self.body);

        match (h.record, base) {
            (Record::Issue, None) => issue_create::Input {
                area,
                actor,
                request_id,
                kind: &h.kind,
                title: &h.title,
                body: Some(body),
                acceptance: criteria,
            }
            .write(workspace, target, &review),
            (Record::Issue, Some(base)) => issue_update::Input {
                area,
                actor,
                request_id,
                issue: &base.id,
                expected: Some(&base.revision),
                title: changes.contains(&"title").then_some(h.title.as_str()),
                body: changes.contains(&"body").then_some(body),
                acceptance: criteria
                    .filter(|_| changes.contains(&"acceptance_criteria"))
                    .map(TextInput::Draft),
                priority: None,
                hold: None,
                clear_hold: false,
            }
            .write(workspace, target, &review),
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
                    request: request_id,
                    kind: &h.kind,
                    title: &h.title,
                    body: &self.body,
                }
                .write(workspace, target, &review)
            }
            (Record::Artifact, None) => artifact::create::Input {
                area: h.link.as_ref().map(|link| link.id.as_str()),
                expected: h.link.as_ref().and_then(|link| link.revision.as_deref()),
                actor,
                request_id,
                kind: &h.kind,
                title: &h.title,
                body,
                delegation_source: None,
            }
            .write(workspace, target, &review),
            (Record::Artifact, Some(base)) => artifact::update::Input {
                area: h.link.as_ref().map(|link| link.id.as_str()),
                actor,
                request_id,
                artifact: &base.id,
                expected: Some(&base.revision),
                body,
            }
            .write(workspace, target, &review),
        }
    }
}
