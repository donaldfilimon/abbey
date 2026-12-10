import { expect, test } from "bun:test";
import { renderToStaticMarkup } from "react-dom/server";
import {
  ActionDecisionPanel,
  ApprovalsView,
  bindActionDecision,
  createDecisionSender,
  freshDecisionId,
} from "../src/views/ApprovalsView";
import type {
  IpcError,
  V4Action,
  V4ActionDecisionReceipt,
} from "../src/ipc/generated";

/**
 * The Approvals section on the Tools surface.
 *
 * Exact input and policy digests are shown before a decision. A decision
 * binds action id + fresh decision id + kind; a conflicting second decision
 * surfaces the daemon's refusal.
 */

const action: V4Action = {
  action_id: "action.one",
  task_id: "task.one",
  attempt_id: "attempt.one",
  run_id: "550e8400-e29b-41d4-a716-446655440001",
  revision: 1,
  operation_id: "read.file",
  resource_label: "approved source",
  preview_digest: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
  input_digest: "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
  target_digest: "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc",
  binding_digest: "dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd",
  expires_at_ms: 100,
  state: "awaiting_approval",
};

test("shows the exact action input and policy before a decision", () => {
  const html = renderToStaticMarkup(<ApprovalsView action={action} />);
  expect(html).toContain("exact action input");
  expect(html).toContain(action.input_digest);
  expect(html).toContain("policy binding");
  expect(html).toContain(action.binding_digest);
  expect(html).toContain(action.resource_label);
  expect(html).toContain(action.preview_digest);
  // The decision controls are present but rendering alone sends nothing.
  expect(html).toContain("Approve");
  expect(html).toContain("Deny");
});

test("a decision binds the action id, a fresh decision id and the kind", () => {
  const decisionId = freshDecisionId();
  const decision = bindActionDecision(action, "approve", decisionId);
  expect(decision.action_id).toBe(action.action_id);
  expect(decision.task_id).toBe(action.task_id);
  expect(decision.attempt_id).toBe(action.attempt_id);
  expect(decision.decision_id).toBe(decisionId);
  expect(decision.kind).toBe("approve");
  expect(decision.preview_digest).toBe(action.preview_digest);
  expect(decision.expected_revision).toBe(action.revision);

  const deny = bindActionDecision(action, "deny");
  expect(deny.kind).toBe("deny");
  expect(deny.decision_id).not.toBe(decisionId);
  expect(deny.action_id).toBe("action.one");

  const panel = renderToStaticMarkup(
    <ActionDecisionPanel
      action={action}
      blocked={false}
      onDecide={() => {}}
    />,
  );
  expect(panel).toContain("fresh decision id");
  expect(panel).toContain(action.action_id);
});

test("a second conflicting decision shows the daemon refusal", async () => {
  let calls = 0;
  const refusal: IpcError = {
    kind: "rejected",
    message: "conflicting decision for this action revision",
    remedy: "Read the action again; do not replay the prior decision id.",
  };
  const decide = async () => {
    calls += 1;
    if (calls === 1) {
      const receipt: V4ActionDecisionReceipt = {
        decision: bindActionDecision(action, "approve", "decide:first"),
        applied_revision: 2,
      };
      return receipt;
    }
    throw refusal;
  };

  const sender = createDecisionSender(decide);
  const first = await sender.send(
    bindActionDecision(action, "approve", "decide:first"),
  );
  expect(first.decision.kind).toBe("approve");
  expect(calls).toBe(1);

  let caught: IpcError | null = null;
  try {
    await sender.send(bindActionDecision(action, "deny", "decide:second"));
  } catch (cause) {
    caught = cause as IpcError;
  }
  expect(calls).toBe(2);
  expect(caught).toEqual(refusal);

  const html = renderToStaticMarkup(
    <ApprovalsView action={action} error={refusal} />,
  );
  expect(html).toContain("conflicting decision for this action revision");
  expect(html).toContain("Request rejected");
});
