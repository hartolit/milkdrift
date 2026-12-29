import type { TaskReadDto, TaskSessionDto, WorkflowOperationDto, TaskChangeDto, WorkflowDecisionDto, WorkflowReadDto } from './protocol.generated';

// Each output from the same producer opens the same task. Link it once
// without counting restricted inputs or repeating the same output.
export function evidenceSources(task: TaskReadDto) {
  const sources = new Map<string, Set<string>>();
  for (const [name, input] of Object.entries(task.frozen?.inputs ?? {})) {
    const source = task.definition.inputs[name];
    if (input.restricted || !input.artifact_id || source?.kind !== 'task_output') continue;
    const outputs = sources.get(source.task) ?? new Set<string>();
    outputs.add(source.output);
    sources.set(source.task, outputs);
  }
  return Array.from(sources, ([id, outputs]) => ({ id, label: outputs.size === 1 ? [...outputs][0] : `${outputs.size} outputs` }));
}

export function effectLabel(effect: string) {
  switch (effect) {
    case 'none': return 'No external effects';
    case 'read_only': return 'Read only';
    case 'idempotent_write':
    case 'non_idempotent_write': return 'May write externally';
    default: return 'Unknown external effects';
  }
}

export function operationDetails(session: TaskSessionDto, op: WorkflowOperationDto) {
  return session.authoring.find(item => item.capability.id === op.capability
    && item.capability.operation === op.operation && item.generation === op.generation);
}

export function availableReviewers(session: TaskSessionDto, operations: WorkflowOperationDto[]) {
  return operations.filter(op => {
    const model = operationDetails(session, op);
    return model?.supports_assessment && (!model.requires_allow_writes || op.allow_writes);
  });
}

export function reviewTargets(workflow: WorkflowReadDto) {
  const review = workflow.review;
  const direction = review?.direction;
  if (!direction) return [];
  return direction.checks.length
    ? direction.checks.filter(check => !Object.hasOwn(direction.approvals, check.name)).map(check => check.name)
    : ['objective'];
}

export function canStartReview(workflow: WorkflowReadDto, session: TaskSessionDto) {
  const review = workflow.review;
  if (!review?.is_owner || !review.can_assess || review.direction?.stopped) return false;
  if (!review.direction) return review.can_steer && session.authoring.some(item => item.supports_assessment);
  return workflow.state !== 'completed' && availableReviewers(session, review.direction.operations).length > 0
    && reviewTargets(workflow).some(check => !review.assessments?.some(item =>
      item.check === check && item.version === review.direction?.version && item.status !== 'disabled'));
}

export type DecisionDraft = { generation: number; decision: WorkflowDecisionDto };
export type Guide = Extract<TaskChangeDto, { kind: 'guide' }>;

export const decisionLabels = {
  enroll: 'Set objective and permissions',
  redirect: 'Redirect work',
  amend: 'Change protected checks',
  attest: 'Approve evidence',
  assess: 'Set up ongoing review',
  disable_assessment: 'Disable review',
  stop: 'Stop workflow',
  finish: 'Finish workflow',
};

export const confirmationLabels = {
  enroll: 'Confirm objective and permissions',
  redirect: 'Confirm redirect',
  amend: 'Confirm amendment',
  attest: 'Confirm approval',
  assess: 'Start ongoing review',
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
