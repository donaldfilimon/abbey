// Action approvals over the separately negotiated v4 admin DecideActions grant.
//
// The reader sees the exact action input digest and policy binding digest
// before any decision. A decision binds the action id, a fresh decision id,
// and the kind; a second conflicting decision is refused by the daemon and
// shown as that refusal — never silently overwritten.

import { useEffect, useRef, useState } from "react";
import { toIpcError, v4DecideAction, v4ReadAction } from "../ipc/client";
import type {
  IpcError,
  V4Action,
  V4ActionDecision,
  V4ActionDecisionKind,
  V4ActionDecisionReceipt,
  V4ActionQuery,
} from "../ipc/generated";
import { ErrorCard } from "./ErrorCard";

export function freshDecisionId(): string {
  return `decide-${crypto.randomUUID()}`;
}

/**
 * Build the exact decision the daemon will see.
 *
 * The decision id is minted here so a retry cannot accidentally reuse one
 * that already bound a different kind.
 */
export function bindActionDecision(
  action: V4Action,
  kind: V4ActionDecisionKind,
  decisionId: string = freshDecisionId(),
): V4ActionDecision {
  return {
    action_id: action.action_id,
    task_id: action.task_id,
    attempt_id: action.attempt_id,
    expected_revision: action.revision,
    preview_digest: action.preview_digest,
    decision_id: decisionId,
    kind,
  };
}

export function createDecisionSender(
  decide: (decision: V4ActionDecision) => Promise<V4ActionDecisionReceipt>,
) {
  const sent = new Set<string>();
  return {
    async send(decision: V4ActionDecision): Promise<V4ActionDecisionReceipt> {
      if (sent.has(decision.decision_id)) {
        throw new Error("decision already sent for this decision id");
      }
      sent.add(decision.decision_id);
      return decide(decision);
    },
    alreadySent(decisionId: string): boolean {
      return sent.has(decisionId);
    },
  };
}

export function ActionDecisionPanel({
  action,
  blocked,
  onDecide,
}: {
  action: V4Action;
  blocked: boolean;
  onDecide: (kind: V4ActionDecisionKind) => void;
}) {
  return (
    <section className="card" role="region" aria-label="Action approval">
      <div className="claim-head">
        <span className="claim-name">
          <code>{action.action_id}</code>
        </span>
        <span className={`badge ${action.state}`}>{action.state}</span>
      </div>
      <p className="claim-note">
        Resource <code>{action.resource_label}</code> · operation{" "}
        <code>{action.operation_id}</code>
      </p>
      <dl className="kv">
        <dt>exact action input</dt>
        <dd>
          <code>{action.input_digest}</code>
        </dd>
        <dt>policy binding</dt>
        <dd>
          <code>{action.binding_digest}</code>
        </dd>
        <dt>preview</dt>
        <dd>
          <code>{action.preview_digest}</code>
        </dd>
        <dt>target</dt>
        <dd>
          <code>{action.target_digest}</code>
        </dd>
        <dt>task</dt>
        <dd>
          <code>{action.task_id}</code>
        </dd>
        <dt>attempt</dt>
        <dd>
          <code>{action.attempt_id}</code>
        </dd>
        <dt>revision</dt>
        <dd>{action.revision}</dd>
      </dl>
      <p className="claim-note">
        A decision binds this action id, a fresh decision id, and the chosen
        kind. Conflicting decisions are refused by the daemon.
      </p>
      <div className="filters">
        <button
          type="button"
          disabled={blocked || action.state !== "awaiting_approval"}
          onClick={() => onDecide("approve")}
        >
          Approve
        </button>
        <button
          type="button"
          className="danger-button"
          disabled={blocked || action.state !== "awaiting_approval"}
          onClick={() => onDecide("deny")}
        >
          Deny
        </button>
      </div>
    </section>
  );
}

interface Props {
  /** Injected action for tests / Tools embedding; live view can look one up. */
  action?: V4Action | null;
  error?: IpcError | null;
  decideAction?: (
    decision: V4ActionDecision,
  ) => Promise<V4ActionDecisionReceipt>;
  readAction?: (query: V4ActionQuery) => Promise<V4Action>;
}

export function ApprovalsView({
  action: injectedAction,
  error: injectedError,
  decideAction = v4DecideAction,
  readAction = v4ReadAction,
}: Props = {}) {
  const [action, setAction] = useState<V4Action | null>(injectedAction ?? null);
  const [error, setError] = useState<IpcError | null>(injectedError ?? null);
  const [receipt, setReceipt] = useState<V4ActionDecisionReceipt | null>(null);
  const [pending, setPending] = useState(false);
  const [taskId, setTaskId] = useState("");
  const [attemptId, setAttemptId] = useState("");
  const [actionId, setActionId] = useState("");
  const sender = useRef(createDecisionSender(decideAction));
  const injected = injectedAction !== undefined || injectedError !== undefined;

  useEffect(() => {
    sender.current = createDecisionSender(decideAction);
  }, [decideAction]);

  function lookup() {
    const query: V4ActionQuery = {
      task_id: taskId.trim(),
      attempt_id: attemptId.trim(),
      action_id: actionId.trim(),
    };
    if (!query.task_id || !query.attempt_id || !query.action_id) return;
    setPending(true);
    setError(null);
    setReceipt(null);
    void readAction(query)
      .then((result) => {
        setAction(result);
      })
      .catch((cause: unknown) => {
        setAction(null);
        setError(toIpcError(cause));
      })
      .finally(() => {
        setPending(false);
      });
  }

  function decide(kind: V4ActionDecisionKind) {
    if (action === null || pending) return;
    const decision = bindActionDecision(action, kind);
    setPending(true);
    setError(null);
    void sender.current
      .send(decision)
      .then((next) => {
        setReceipt(next);
        setAction((prev) =>
          prev === null
            ? prev
            : {
                ...prev,
                revision: next.applied_revision,
                state: kind === "approve" ? "approved" : "denied",
              },
        );
      })
      .catch((cause: unknown) => {
        setError(toIpcError(cause));
      })
      .finally(() => {
        setPending(false);
      });
  }

  return (
    <>
      <h2>Approvals</h2>
      <p className="subtitle">
        Exact action decisions over <code>app_v4_read_action</code> /{" "}
        <code>app_v4_decide_action</code>. The input digest and policy binding are
        shown before any decision; this section never invents an action.
      </p>

      {!injected && (
        <div className="filters">
          <label>
            Task{" "}
            <input
              type="search"
              spellCheck={false}
              autoComplete="off"
              value={taskId}
              onChange={(event) => setTaskId(event.target.value)}
            />
          </label>
          <label>
            Attempt{" "}
            <input
              type="search"
              spellCheck={false}
              autoComplete="off"
              value={attemptId}
              onChange={(event) => setAttemptId(event.target.value)}
            />
          </label>
          <label>
            Action{" "}
            <input
              type="search"
              spellCheck={false}
              autoComplete="off"
              value={actionId}
              onChange={(event) => setActionId(event.target.value)}
            />
          </label>
          <button type="button" disabled={pending} onClick={lookup}>
            {pending ? "reading…" : "Read action"}
          </button>
        </div>
      )}

      {error !== null && <ErrorCard error={error} />}

      {action !== null && (
        <ActionDecisionPanel
          action={action}
          blocked={pending}
          onDecide={decide}
        />
      )}

      {receipt !== null && (
        <div className="card">
          <strong>Decision recorded</strong>
          <p>
            action <code>{receipt.decision.action_id}</code> · decision{" "}
            <code>{receipt.decision.decision_id}</code> ·{" "}
            <code>{receipt.decision.kind}</code> · applied revision{" "}
            {receipt.applied_revision}
          </p>
        </div>
      )}

      {action === null && error === null && injectedAction === null && (
        <div className="card muted">
          No action is loaded. Look one up by exact task, attempt, and action
          id — this view does not invent pending approvals.
        </div>
      )}
    </>
  );
}
