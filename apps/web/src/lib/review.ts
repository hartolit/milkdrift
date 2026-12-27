import type { TaskChangeDto, WorkflowDecisionDto, WorkflowReadDto } from './protocol.generated';

export type DecisionDraft = { generation: number; decision: WorkflowDecisionDto };
export type Guide = Extract<TaskChangeDto, { kind: 'guide' }>;

export const decisionLabels = {
  enroll: 'Start manual steering',
  redirect: 'Redirect work',
  amend: 'Change protected checks',
  attest: 'Approve evidence',
  assess: 'Allow ongoing assessment',
  disable_assessment: 'Disable assessment',
  stop: 'Stop workflow',
  finish: 'Finish workflow',
};

export const confirmationLabels = {
  enroll: 'Confirm enrollment',
  redirect: 'Confirm redirect',
  amend: 'Confirm amendment',
  attest: 'Confirm approval',
  assess: 'Confirm assessment',
  disable_assessment: 'Confirm disable',
  stop: 'Confirm stop',
  finish: 'Confirm finish',
};

// Scope controls which actions we offer, including replay. Only a fresh
// daemon review can establish whether a new decision is ready to commit.
export function canGuide(workflow: WorkflowReadDto | null, decision: WorkflowDecisionDto): boolean {
  if (!workflow?.review) return false;
  const { review } = workflow;
  switch (decision.kind) {
    case 'enroll': return review.can_steer && (!decision.checks.length || review.can_amend);
    case 'amend': return review.can_amend;
    case 'attest': {
      const check = review.direction?.checks.find((entry) => entry.name === decision.check);
      return review.can_attest && !!check && (!check.owner_approval || review.is_owner);
    }
    case 'assess': return !!review.direction && review.is_owner && review.can_assess;
    case 'disable_assessment': return !!review.direction && review.is_owner && review.can_withdraw_assessment;
    case 'stop': return review.can_steer && workflow.can_stop;
    case 'finish':
    case 'redirect': return review.can_steer;
  }
}
