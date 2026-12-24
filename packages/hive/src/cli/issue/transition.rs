use crate::cli::{
    AgentRole, IssueAcceptArgs, IssueClaimArgs, IssueReconcileArgs, IssueReleaseArgs,
    IssueReviewArgs, IssueSubmitArgs, IssueSubmitEpicArgs, IssueTransitionArgs,
};

pub(crate) enum IssueTransitionCommand {
    Select(IssueTransitionArgs),
    Claim(IssueClaimArgs),
    Cancel(IssueReconcileArgs),
    Reopen(IssueReconcileArgs),
    Release(IssueReleaseArgs),
    Recover(IssueReleaseArgs),
    Submit(IssueSubmitArgs),
    SubmitEpic(IssueSubmitEpicArgs),
    RequestChanges(IssueReviewArgs),
    Accept(IssueAcceptArgs),
}

impl IssueTransitionCommand {
    pub(crate) fn args(&self) -> &IssueTransitionArgs {
        match self {
            Self::Select(args) => args,
            Self::Claim(args) => &args.transition,
            Self::Cancel(args) | Self::Reopen(args) => &args.transition,
            Self::Release(args) | Self::Recover(args) => &args.stopped.claim_args.transition,
            Self::Submit(args) => &args.stopped.claim_args.transition,
            Self::SubmitEpic(args) => &args.transition,
            Self::RequestChanges(args) => &args.transition,
            Self::Accept(args) => &args.review.transition,
        }
    }

    pub(in crate::cli) fn assign_role(&mut self, role: Option<AgentRole>) {
        let args = match self {
            Self::Select(args) => args,
            Self::Claim(args) => &mut args.transition,
            Self::Cancel(args) | Self::Reopen(args) => &mut args.transition,
            Self::Release(args) => &mut args.stopped.claim_args.transition,
            // Recovery always requires a reviewed decision for the stopped Claim.
            Self::Recover(_) => return,
            Self::Submit(args) => &mut args.stopped.claim_args.transition,
            Self::SubmitEpic(args) => &mut args.transition,
            Self::RequestChanges(args) => &mut args.transition,
            Self::Accept(args) => &mut args.review.transition,
        };
        args.review.role = role;
    }
}
