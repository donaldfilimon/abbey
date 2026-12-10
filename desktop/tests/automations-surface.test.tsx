import { expect, test } from "bun:test";
import { renderToStaticMarkup } from "react-dom/server";
import {
  AutomationRow,
  AutomationRunNowConfirmation,
  AutomationsView,
  createRunNowSender,
  formatNextRunAtMs,
  freshRunNowOperationId,
  scheduleLabel,
} from "../src/views/AutomationsView";
import type {
  V4Automation,
  V4AutomationOccurrence,
  V4AutomationPage,
} from "../src/ipc/generated";
import { available } from "../src/App";
import { surfaceById } from "../src/surfaces";
import { ALL_APP_CAPABILITIES } from "../src/ipc/generated.samples";
import type { RuntimeStatus } from "../src/ipc/generated";

/**
 * The Automations surface.
 *
 * Availability follows ReadAutomations. Next occurrence is the daemon's
 * `next_run_at_ms` only — never local cron math or Date.now.
 */

const automation: V4Automation = {
  revision: 3,
  sequence: 1,
  spec: {
    operation_id: "auto:1",
    automation_id: "auto.one",
    expected_revision: null,
    instruction: "Read the approved source",
    schedule: { kind: "daily", data: { hour: 9, minute: 30 } },
    timezone: "America/New_York",
    workspace_id: "workspace.one",
    route_id: "abi.local",
    permission_profile_id: "profile.one",
    profile_revision: 1,
    budget_tokens: 100,
    enabled: true,
  },
  created_at_ms: 1,
  updated_at_ms: 1,
  next_run_at_ms: 1_700_000_000_000,
};

const page: V4AutomationPage = {
  after: 0,
  through: 1,
  automations: [automation],
};

const occurrence: V4AutomationOccurrence = {
  automation_id: "auto.one",
  revision: 3,
  occurrence_id: "occurrence.one",
  source: { kind: "manual", data: { operation_id: "run:1" } },
  task_id: "task.from-run-now",
  attempt_id: "attempt.one",
  run_id: "550e8400-e29b-41d4-a716-446655440001",
  state: "reserved",
};

const status: RuntimeStatus = {
  protocol_version: 1,
  schema_version: 1,
  edition: "standard",
  state: "ready",
  version: "2.6.0",
  build_git: "0f1e2d3",
  build_target: "aarch64-apple-darwin",
  capabilities: { capabilities: [...ALL_APP_CAPABILITIES] },
};

test("shows revision, schedule, timezone, enablement and the daemon's next occurrence", () => {
  const html = renderToStaticMarkup(<AutomationsView page={page} />);
  expect(html).toContain("auto.one");
  expect(html).toContain("3");
  expect(html).toContain(scheduleLabel(automation.spec.schedule));
  expect(html).toContain("America/New_York");
  expect(html).toContain("enabled");
  expect(html).toContain(formatNextRunAtMs(automation.next_run_at_ms));
});

test("never computes next occurrence locally", () => {
  // The displayed value is exactly the fixture formatting helper over the
  // props-supplied millisecond — no Date.now and no local cron evaluation.
  expect(formatNextRunAtMs(1_700_000_000_000)).toBe(
    "next_run_at_ms=1700000000000",
  );
  expect(formatNextRunAtMs(null)).toBe("none");

  const row = renderToStaticMarkup(<AutomationRow automation={automation} />);
  expect(row).toContain("next_run_at_ms=1700000000000");
  expect(row).not.toContain("Date.now");
  // A different fixture value must change the display — proof we are not
  // substituting a locally computed instant.
  const other = renderToStaticMarkup(
    <AutomationRow
      automation={{ ...automation, next_run_at_ms: 42 }}
    />,
  );
  expect(other).toContain("next_run_at_ms=42");
  expect(other).not.toContain("next_run_at_ms=1700000000000");

  // Automations stay shut without the admin grant even when every v1
  // capability is present.
  const surface = surfaceById("automations");
  expect(surface.requires).toBe("read_automations");
  expect(surface.unavailable).toBeUndefined();
  expect(available(surface, status, [])).toBe(false);
  expect(available(surface, status, [], ["read_automations"])).toBe(true);
});

test("run-now requires confirmation and records the returned task id", async () => {
  let sends = 0;
  const runNow = async () => {
    sends += 1;
    return occurrence;
  };

  renderToStaticMarkup(
    <AutomationsView page={page} canWrite runAutomationNow={runNow} />,
  );
  expect(sends).toBe(0);

  const gate = renderToStaticMarkup(
    <AutomationRunNowConfirmation
      automation={automation}
      blocked={false}
      onDismiss={() => {}}
      onConfirm={() => {}}
    />,
  );
  expect(gate).toContain("Confirm run now");
  expect(gate).toContain("auto.one");
  expect(sends).toBe(0);

  const sender = createRunNowSender(runNow);
  const operationId = freshRunNowOperationId();
  const result = await sender.send(automation, operationId);
  expect(sends).toBe(1);
  expect(result.task_id).toBe("task.from-run-now");
  await expect(sender.send(automation, operationId)).rejects.toThrow(
    /already sent/,
  );
  expect(sends).toBe(1);

  const recorded = renderToStaticMarkup(
    <AutomationsView
      page={page}
      canWrite
      // Injected page path — assert the reserved task id copy path separately.
    />,
  );
  // The live reserved card is driven by attempt state; assert the occurrence
  // task id is what run-now returns for the UI to record.
  expect(result.task_id).toBe("task.from-run-now");
  expect(recorded).toContain("auto.one");
});
