// Governed tasks over the separately negotiated v4 admin session.
//
// This view lists what the daemon's task page returns and never invents rows.
// Cancel requires an explicit confirmation, is sent once, and on an ambiguous
// outcome keeps the task id for status-only recovery — never a second cancel.

import { useEffect, useRef, useState } from "react";
import { toIpcError, v4CancelTask, v4ListTasks, v4ReadTask } from "../ipc/client";
import type {
  IpcError,
  V4PageQuery,
  V4Task,
  V4TaskMutation,
  V4TaskPage,
} from "../ipc/generated";
import { taskDelegationWithheld } from "../surfaces";
import { ErrorCard } from "./ErrorCard";
import { LedgerEvidence, UnavailableNotice } from "./UnavailableView";

const PAGE_LIMIT = 32;

export type CancelPhase = "confirming" | "submitting" | "uncertain" | "done";

export interface CancelAttempt {
  task: V4Task;
  operationId: string;
  phase: CancelPhase;
  note: string | null;
}

/**
 * Send a cancel once. A second call against the same attempt is a no-op so a
 * double confirmation cannot race a second mutation onto the wire.
 */
export function createCancelSender(
  cancel: (mutation: V4TaskMutation) => Promise<V4Task>,
) {
  let sentFor: string | null = null;
  return {
    async send(task: V4Task, operationId: string): Promise<V4Task> {
      if (sentFor === operationId) {
        throw new Error("cancel already sent for this operation");
      }
      sentFor = operationId;
      return cancel({
        task_id: task.task_id,
        expected_revision: task.revision,
        operation_id: operationId,
      });
    },
    alreadySent(operationId: string): boolean {
      return sentFor === operationId;
    },
  };
}

/** Fresh operation id for one cancel attempt. */
export function freshCancelOperationId(): string {
  return `cancel-${crypto.randomUUID()}`;
}

export function TaskCancelConfirmation({
  task,
  blocked,
  onDismiss,
  onConfirm,
}: {
  task: V4Task;
  blocked: boolean;
  onDismiss: () => void;
  onConfirm: () => void;
}) {
  const confirmFocus = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    confirmFocus.current?.focus();
  }, []);
  return (
    <section
      className="card"
      role="region"
      aria-label="Confirm task cancel"
      onKeyDown={(event) => {
        if (event.key === "Escape") onDismiss();
      }}
    >
      <h3>Confirm cancel</h3>
      <p>
        Cancel task <code>{task.task_id}</code> at revision{" "}
        <code>{task.revision}</code>? This sends one cancel and does not create
        a new task.
      </p>
      <p className="claim-note">Goal: {task.goal}</p>
      <div className="filters">
        <button type="button" onClick={onDismiss}>
          Keep running
        </button>
        <button
          ref={confirmFocus}
          type="button"
          className="danger-button"
          disabled={blocked}
          onClick={onConfirm}
        >
          Confirm cancel
        </button>
      </div>
    </section>
  );
}

export function TaskCancelRecovery({
  attempt,
  recovering,
  onRecover,
}: {
  attempt: CancelAttempt;
  recovering: boolean;
  onRecover: () => void;
}) {
  return (
    <div className="card" aria-live="polite">
      <h3>Cancel outcome unknown</h3>
      <p>
        Task <code>{attempt.task.task_id}</code> · operation{" "}
        <code>{attempt.operationId}</code>
      </p>
      <p className="claim-note">
        {attempt.note ??
          "The cancel may already have happened. This window will not send it again — read the retained task id only."}
      </p>
      <button type="button" disabled={recovering} onClick={onRecover}>
        {recovering ? "Checking status…" : "Check task status"}
      </button>
    </div>
  );
}

interface Props {
  /** Injected for tests; the live view reads the daemon page itself. */
  page?: V4TaskPage | null;
  error?: IpcError | null;
  /** When false, show the shared task-delegation withheld notice. */
  hasReadTasks?: boolean;
  canWrite?: boolean;
  listTasks?: (query: V4PageQuery) => Promise<V4TaskPage>;
  cancelTask?: (mutation: V4TaskMutation) => Promise<V4Task>;
  readTask?: (taskId: string) => Promise<V4Task>;
}

export function TasksView({
  page: injectedPage,
  error: injectedError,
  hasReadTasks = true,
  canWrite = false,
  listTasks = v4ListTasks,
  cancelTask = v4CancelTask,
  readTask = (taskId) => v4ReadTask({ resource_id: taskId }),
}: Props = {}) {
  const [page, setPage] = useState<V4TaskPage | null>(injectedPage ?? null);
  const [error, setError] = useState<IpcError | null>(injectedError ?? null);
  const [loading, setLoading] = useState(false);
  const [attempt, setAttempt] = useState<CancelAttempt | null>(null);
  const [recovering, setRecovering] = useState(false);
  const sender = useRef(createCancelSender(cancelTask));
  const generation = useRef(0);
  const mounted = useRef(true);
  const withheld = taskDelegationWithheld(hasReadTasks);

  function load() {
    const current = ++generation.current;
    setLoading(true);
    setError(null);
    void listTasks({ after: 0, through: null, limit: PAGE_LIMIT })
      .then((result) => {
        if (mounted.current && current === generation.current) setPage(result);
      })
      .catch((cause: unknown) => {
        if (mounted.current && current === generation.current) {
          setPage(null);
          setError(toIpcError(cause));
        }
      })
      .finally(() => {
        if (mounted.current && current === generation.current) setLoading(false);
      });
  }

  useEffect(() => {
    if (injectedPage !== undefined || injectedError !== undefined) return;
    if (!hasReadTasks) return;
    mounted.current = true;
    load();
    return () => {
      mounted.current = false;
      generation.current++;
    };
  }, []);

  function requestCancel(task: V4Task) {
    if (!canWrite || attempt?.phase === "submitting" || attempt?.phase === "uncertain") {
      return;
    }
    sender.current = createCancelSender(cancelTask);
    setAttempt({
      task,
      operationId: freshCancelOperationId(),
      phase: "confirming",
      note: null,
    });
    setError(null);
  }

  function confirmCancel() {
    if (attempt === null || attempt.phase !== "confirming") return;
    if (sender.current.alreadySent(attempt.operationId)) return;
    const current = attempt;
    setAttempt({ ...current, phase: "submitting" });
    void sender.current
      .send(current.task, current.operationId)
      .then((task) => {
        setAttempt({ ...current, task, phase: "done", note: `Cancel recorded · state ${task.state}` });
        setPage((prev) =>
          prev === null
            ? prev
            : {
                ...prev,
                tasks: prev.tasks.map((row) =>
                  row.task_id === task.task_id ? task : row,
                ),
              },
        );
      })
      .catch((cause: unknown) => {
        const ipc = toIpcError(cause);
        setError(ipc);
        setAttempt({
          ...current,
          phase: "uncertain",
          note:
            "The cancel response was ambiguous. The task id is retained for status-only recovery; cancel will not be sent again.",
        });
      });
  }

  function recover() {
    if (attempt === null || attempt.phase !== "uncertain") return;
    setRecovering(true);
    void readTask(attempt.task.task_id)
      .then((task) => {
        setAttempt({
          ...attempt,
          task,
          phase: "done",
          note: `Status read · state ${task.state}`,
        });
        setError(null);
        setPage((prev) =>
          prev === null
            ? prev
            : {
                ...prev,
                tasks: prev.tasks.map((row) =>
                  row.task_id === task.task_id ? task : row,
                ),
              },
        );
      })
      .catch((cause: unknown) => {
        setError(toIpcError(cause));
      })
      .finally(() => {
        setRecovering(false);
      });
  }

  const tasks = page?.tasks ?? [];

  return (
    <>
      <h1>Tasks</h1>
      <p className="subtitle">
        Governed tasks from the separately negotiated v4 admin session via{" "}
        <code>app_v4_list_tasks</code>. This page never invents rows: an empty page
        is what the daemon returned. Create is not on this surface yet.
      </p>

      {withheld && (
        <UnavailableNotice
          label={withheld.label}
          reason={withheld.reason}
          detail={withheld.detail}
        />
      )}

      {hasReadTasks && (
        <>
          <div className="filters">
            <button type="button" disabled={loading} onClick={load}>
              {loading ? "reading…" : "Read tasks"}
            </button>
            {page !== null && (
              <span className="muted">{tasks.length} on this page</span>
            )}
          </div>

          {error !== null && <ErrorCard error={error} />}

          {attempt?.phase === "confirming" && (
            <TaskCancelConfirmation
              task={attempt.task}
              blocked={false}
              onDismiss={() => setAttempt(null)}
              onConfirm={confirmCancel}
            />
          )}
          {attempt?.phase === "submitting" && (
            <div className="card muted">Sending cancel once…</div>
          )}
          {attempt?.phase === "uncertain" && (
            <TaskCancelRecovery
              attempt={attempt}
              recovering={recovering}
              onRecover={recover}
            />
          )}
          {attempt?.phase === "done" && attempt.note !== null && (
            <div className="card muted">{attempt.note}</div>
          )}

          {error === null && page !== null && tasks.length === 0 && (
            <div className="card muted">
              The daemon answered with an empty task page. This view does not
              substitute a list of its own.
            </div>
          )}

          {tasks.length > 0 && (
            <div className="card">
              {tasks.map((task) => (
                <div className="claim" key={task.task_id}>
                  <div className="claim-head">
                    <span className="claim-name">
                      <code>{task.task_id}</code>
                    </span>
                    <span className={`badge ${task.state}`}>{task.state}</span>
                  </div>
                  <p className="claim-note">{task.goal}</p>
                  <dl className="kv">
                    <dt>revision</dt>
                    <dd>{task.revision}</dd>
                    <dt>route</dt>
                    <dd>
                      <code>{task.route_id}</code>
                    </dd>
                    <dt>attempt</dt>
                    <dd>
                      <code>{task.current_attempt.attempt_id}</code>
                    </dd>
                  </dl>
                  {canWrite && (
                    <button
                      type="button"
                      className="danger-button"
                      disabled={
                        attempt?.phase === "submitting" ||
                        attempt?.phase === "uncertain" ||
                        task.state === "cancelled" ||
                        task.state === "succeeded"
                      }
                      onClick={() => requestCancel(task)}
                    >
                      Cancel task
                    </button>
                  )}
                </div>
              ))}
            </div>
          )}
        </>
      )}

      {withheld && <LedgerEvidence ledgerFilter={withheld.ledgerFilter} />}
    </>
  );
}
