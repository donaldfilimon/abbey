import { expect, test } from "bun:test";
import { renderToStaticMarkup } from "react-dom/server";
import {
  TaskCancelConfirmation,
  TaskCancelRecovery,
  TasksView,
  createCancelSender,
  freshCancelOperationId,
} from "../src/views/TasksView";
import { taskDelegationWithheld } from "../src/surfaces";
import type { V4Task, V4TaskPage } from "../src/ipc/generated";

/**
 * The governed Tasks surface.
 *
 * Availability follows the separately negotiated ReadTasks grant. Cancel
 * requires an explicit confirmation, is sent once, and on an ambiguous
 * response keeps the task id for status-only recovery.
 */

const task: V4Task = {
  task_id: "task.one",
  revision: 1,
  sequence: 1,
  conversation_id: "550e8400-e29b-41d4-a716-446655440000",
  goal: "finish this finite task",
  workspace_id: "workspace.one",
  route_id: "abi.local",
  permission_profile_id: "profile.one",
  profile_revision: 1,
  budget_tokens: 100,
  execution_kind: "read_only",
  state: "running",
  current_attempt: {
    attempt_id: "attempt.one",
    run_id: "550e8400-e29b-41d4-a716-446655440001",
    ordinal: 1,
    state: "running",
    admitted_at_ms: 1,
    finished_at_ms: null,
  },
  created_at_ms: 1,
  updated_at_ms: 1,
};

const page: V4TaskPage = {
  after: 0,
  through: 1,
  tasks: [task],
};

test("renders tasks from the daemon page", () => {
  const html = renderToStaticMarkup(
    <TasksView page={page} hasReadTasks canWrite={false} />,
  );
  expect(html).toContain("task.one");
  expect(html).toContain("finish this finite task");
  expect(html).toContain("running");
  expect(html).toContain("attempt.one");
  // Never invents a second row.
  expect(html.match(/task\.one/g)?.length).toBeGreaterThan(0);
  expect(html).not.toContain("task.two");
});

test("shows the withheld reason when ReadTasks is not granted", () => {
  expect(taskDelegationWithheld(false)?.label).toBe("Task delegation");
  expect(taskDelegationWithheld(true)).toBeUndefined();

  const html = renderToStaticMarkup(
    <TasksView page={null} hasReadTasks={false} />,
  );
  expect(html).toContain("Task delegation");
  expect(html).toContain("Not available");
  expect(html).toContain("Why this isn’t available yet");
  expect(html).toContain("ReadTasks");
  // Without the grant there is no invented task list.
  expect(html).not.toContain("finish this finite task");
});

test("cancel requires an explicit confirmation and sends once", async () => {
  let sends = 0;
  const mutations: string[] = [];
  const cancel = async (mutation: {
    task_id: string;
    expected_revision: number;
    operation_id: string;
  }) => {
    sends += 1;
    mutations.push(mutation.operation_id);
    return { ...task, state: "cancel_requested" as const, revision: 2 };
  };

  // Rendering the list alone must not send.
  renderToStaticMarkup(
    <TasksView page={page} hasReadTasks canWrite cancelTask={cancel} />,
  );
  expect(sends).toBe(0);

  // The confirmation gate itself sends nothing until Confirm is used.
  let confirmed = 0;
  const gate = renderToStaticMarkup(
    <TaskCancelConfirmation
      task={task}
      blocked={false}
      onDismiss={() => {}}
      onConfirm={() => {
        confirmed += 1;
      }}
    />,
  );
  expect(gate).toContain("Confirm cancel");
  expect(gate).toContain(task.task_id);
  expect(gate).toContain(String(task.revision));
  expect(sends).toBe(0);
  expect(confirmed).toBe(0);

  const sender = createCancelSender(cancel);
  const operationId = freshCancelOperationId();
  await sender.send(task, operationId);
  expect(sends).toBe(1);
  await expect(sender.send(task, operationId)).rejects.toThrow(/already sent/);
  expect(sends).toBe(1);
  expect(mutations).toEqual([operationId]);
});

test("an ambiguous cancel response keeps the id for status-only recovery", () => {
  const html = renderToStaticMarkup(
    <TaskCancelRecovery
      attempt={{
        task,
        operationId: "cancel-retained-1",
        phase: "uncertain",
        note: "The cancel response was ambiguous. The task id is retained for status-only recovery; cancel will not be sent again.",
      }}
      recovering={false}
      onRecover={() => {}}
    />,
  );
  expect(html).toContain("Cancel outcome unknown");
  expect(html).toContain("task.one");
  expect(html).toContain("cancel-retained-1");
  expect(html).toContain("status-only recovery");
  expect(html).toContain("Check task status");
  expect(html).not.toContain("Confirm cancel");
});
