// Durable automations over the separately negotiated v4 admin session.
//
// Next occurrence comes only from the daemon's `next_run_at_ms`. This view
// never runs local cron math or reads the wall clock to invent a schedule.

import { useEffect, useRef, useState } from "react";
import {
  toIpcError,
  v4ListAutomations,
  v4RunAutomationNow,
} from "../ipc/client";
import type {
  IpcError,
  V4Automation,
  V4AutomationOccurrence,
  V4AutomationPage,
  V4AutomationRun,
  V4PageQuery,
  V4ScheduleKind,
} from "../ipc/generated";
import { ErrorCard } from "./ErrorCard";

const PAGE_LIMIT = 32;

/** Human label for the daemon's schedule value — display only, never a clock. */
export function scheduleLabel(schedule: V4ScheduleKind): string {
  switch (schedule.kind) {
    case "once":
      return `once at_ms=${schedule.data.at_ms}`;
    case "hourly":
      return `hourly minute=${schedule.data.minute}`;
    case "daily":
      return `daily ${schedule.data.hour}:${String(schedule.data.minute).padStart(2, "0")}`;
    case "weekly":
      return `weekly weekday=${schedule.data.weekday} ${schedule.data.hour}:${String(schedule.data.minute).padStart(2, "0")}`;
    case "cron":
      return `cron ${schedule.data.expression}`;
    default: {
      const _exhaustive: never = schedule;
      return String(_exhaustive);
    }
  }
}

/**
 * Format the daemon's next occurrence for display.
 *
 * Pass-through of the provided millisecond value only — no Date.now, no
 * local schedule evaluation.
 */
export function formatNextRunAtMs(nextRunAtMs: number | null): string {
  if (nextRunAtMs === null) return "none";
  return `next_run_at_ms=${nextRunAtMs}`;
}

export type RunNowPhase = "confirming" | "submitting" | "done";

export interface RunNowAttempt {
  automation: V4Automation;
  operationId: string;
  phase: RunNowPhase;
  occurrence: V4AutomationOccurrence | null;
  note: string | null;
}

export function createRunNowSender(
  runNow: (run: V4AutomationRun) => Promise<V4AutomationOccurrence>,
) {
  let sentFor: string | null = null;
  return {
    async send(
      automation: V4Automation,
      operationId: string,
    ): Promise<V4AutomationOccurrence> {
      if (sentFor === operationId) {
        throw new Error("run-now already sent for this operation");
      }
      sentFor = operationId;
      return runNow({
        automation_id: automation.spec.automation_id,
        expected_revision: automation.revision,
        operation_id: operationId,
      });
    },
    alreadySent(operationId: string): boolean {
      return sentFor === operationId;
    },
  };
}

export function freshRunNowOperationId(): string {
  return `run-${crypto.randomUUID()}`;
}

export function AutomationRunNowConfirmation({
  automation,
  blocked,
  onDismiss,
  onConfirm,
}: {
  automation: V4Automation;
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
      aria-label="Confirm run automation now"
      onKeyDown={(event) => {
        if (event.key === "Escape") onDismiss();
      }}
    >
      <h3>Confirm run now</h3>
      <p>
        Run automation <code>{automation.spec.automation_id}</code> at revision{" "}
        <code>{automation.revision}</code> once? The daemon reserves the
        occurrence; this window does not compute the next schedule.
      </p>
      <div className="filters">
        <button type="button" onClick={onDismiss}>
          Cancel
        </button>
        <button
          ref={confirmFocus}
          type="button"
          disabled={blocked}
          onClick={onConfirm}
        >
          Confirm run now
        </button>
      </div>
    </section>
  );
}

export function AutomationRow({ automation }: { automation: V4Automation }) {
  return (
    <div className="claim">
      <div className="claim-head">
        <span className="claim-name">
          <code>{automation.spec.automation_id}</code>
        </span>
        <span className={`badge ${automation.spec.enabled ? "enabled" : "disabled"}`}>
          {automation.spec.enabled ? "enabled" : "disabled"}
        </span>
      </div>
      <p className="claim-note">{automation.spec.instruction}</p>
      <dl className="kv">
        <dt>revision</dt>
        <dd>{automation.revision}</dd>
        <dt>schedule</dt>
        <dd>{scheduleLabel(automation.spec.schedule)}</dd>
        <dt>timezone</dt>
        <dd>
          <code>{automation.spec.timezone}</code>
        </dd>
        <dt>enablement</dt>
        <dd>{automation.spec.enabled ? "enabled" : "disabled"}</dd>
        <dt>next occurrence</dt>
        <dd>
          <code>{formatNextRunAtMs(automation.next_run_at_ms)}</code>
        </dd>
      </dl>
    </div>
  );
}

interface Props {
  page?: V4AutomationPage | null;
  error?: IpcError | null;
  canWrite?: boolean;
  listAutomations?: (query: V4PageQuery) => Promise<V4AutomationPage>;
  runAutomationNow?: (
    run: V4AutomationRun,
  ) => Promise<V4AutomationOccurrence>;
}

export function AutomationsView({
  page: injectedPage,
  error: injectedError,
  canWrite = false,
  listAutomations = v4ListAutomations,
  runAutomationNow = v4RunAutomationNow,
}: Props = {}) {
  const [page, setPage] = useState<V4AutomationPage | null>(injectedPage ?? null);
  const [error, setError] = useState<IpcError | null>(injectedError ?? null);
  const [loading, setLoading] = useState(false);
  const [attempt, setAttempt] = useState<RunNowAttempt | null>(null);
  const sender = useRef(createRunNowSender(runAutomationNow));
  const generation = useRef(0);
  const mounted = useRef(true);

  function load() {
    const current = ++generation.current;
    setLoading(true);
    setError(null);
    void listAutomations({ after: 0, through: null, limit: PAGE_LIMIT })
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
    mounted.current = true;
    load();
    return () => {
      mounted.current = false;
      generation.current++;
    };
  }, []);

  function requestRunNow(automation: V4Automation) {
    if (!canWrite || attempt?.phase === "submitting") return;
    sender.current = createRunNowSender(runAutomationNow);
    setAttempt({
      automation,
      operationId: freshRunNowOperationId(),
      phase: "confirming",
      occurrence: null,
      note: null,
    });
    setError(null);
  }

  function confirmRunNow() {
    if (attempt === null || attempt.phase !== "confirming") return;
    if (sender.current.alreadySent(attempt.operationId)) return;
    const current = attempt;
    setAttempt({ ...current, phase: "submitting" });
    void sender.current
      .send(current.automation, current.operationId)
      .then((occurrence) => {
        setAttempt({
          ...current,
          phase: "done",
          occurrence,
          note: `Run reserved · task ${occurrence.task_id}`,
        });
      })
      .catch((cause: unknown) => {
        setError(toIpcError(cause));
        setAttempt(null);
      });
  }

  const automations = page?.automations ?? [];

  return (
    <>
      <h1>Automations</h1>
      <p className="subtitle">
        Durable automations from the separately negotiated v4 admin session via{" "}
        <code>app_v4_list_automations</code>. The next occurrence is the daemon&apos;s{" "}
        <code>next_run_at_ms</code> only — this window does not compute schedules.
      </p>

      <div className="filters">
        <button type="button" disabled={loading} onClick={load}>
          {loading ? "reading…" : "Read automations"}
        </button>
        {page !== null && (
          <span className="muted">{automations.length} on this page</span>
        )}
      </div>

      {error !== null && <ErrorCard error={error} />}

      {attempt?.phase === "confirming" && (
        <AutomationRunNowConfirmation
          automation={attempt.automation}
          blocked={false}
          onDismiss={() => setAttempt(null)}
          onConfirm={confirmRunNow}
        />
      )}
      {attempt?.phase === "submitting" && (
        <div className="card muted">Sending run-now once…</div>
      )}
      {attempt?.phase === "done" && attempt.occurrence !== null && (
        <div className="card">
          <strong>Run reserved</strong>
          <p>
            task id <code>{attempt.occurrence.task_id}</code> · occurrence{" "}
            <code>{attempt.occurrence.occurrence_id}</code>
          </p>
        </div>
      )}

      {error === null && page !== null && automations.length === 0 && (
        <div className="card muted">
          The daemon answered with an empty automation page. This view does not
          substitute a list of its own.
        </div>
      )}

      {automations.length > 0 && (
        <div className="card">
          {automations.map((automation) => (
            <div key={automation.spec.automation_id}>
              <AutomationRow automation={automation} />
              {canWrite && (
                <button
                  type="button"
                  disabled={attempt?.phase === "submitting"}
                  onClick={() => requestRunNow(automation)}
                >
                  Run now
                </button>
              )}
            </div>
          ))}
        </div>
      )}
    </>
  );
}
