# Sibling change requests (Class A index Task 2)

Requests only. No `../abi` or `../wdbx` edit from Abbey. Donald must send/approve each to the sibling owners; acknowledgements append here.

Pinned consumers today: ABI `63d2bc0a393c3c3837eadab0d18bc2fc1fff5c78`, WDBX `612d3570f9ab0d842519aa4dbc4cb977aa33c9e0` (`.github/workflows/rust.yml`).

## (a) `corpus-patterns`

- **Requester:** `corpus-patterns`
- **Defect:** Corpus schema identifier/digest patterns are unanchored.
- **Abbey consumer:** `tests/abbey_contracts.rs` anchoring regression (red until re-vendor).
- **Pin update:** Re-vendor `contracts/abbey/` after ABI corpus fix; bump any lock digest Abbey checks.

## (b) `corpus-command`

- **Requester:** `corpus-command`
- **Defect:** Corpus README documents a verification command that may not match the tool surface.
- **Abbey consumer:** `docs/verification/2026-10-27-corpus-command.md` plus a re-run of the documented command.
- **Pin update:** Confirm or repair upstream README; Abbey only records the verified command.

## (c) `model-request-validation` (ABI elapsed-duration half)

- **Requester:** `model-request-validation`
- **Defect:** `RunContext::finish` must consult elapsed duration for bound enforcement.
- **Abbey consumer:** Local half already evidenced in `2026-10-27-model-request-validation.md`; remaining channel waits on ABI.
- **Pin update:** Reviewed ABI revision exporting the elapsed-duration behaviour.

## (d) `production-model` (OB-12)

- **Requester:** `production-model`
- **Defect:** Gemma 4 architecture + compressed-tensor loader missing in ABI / reviewed Candle path.
- **Abbey consumer:** Inert production-model acceptance harness (models plan Task 8).
- **Pin update:** Sibling revision that loads the licensed base; Abbey never trains as a side effect of the gate.

## (e) `production-adapters` (OB-15)

- **Requester:** `production-adapters`
- **Defect:** Bounded trainer + held-out evaluation contract.
- **Abbey consumer:** Inert adapter acceptance harness (models plan Task 5).
- **Pin update:** Reviewed trainer contract revision.

## (f) `worker-runtime`

- **Requester:** `worker-runtime`
- **Defect:** `abi-worker` authenticated job protocol for multi-process / VM workers.
- **Abbey consumer:** Worker inventory + jobs surface (models plan Task 13).
- **Pin update:** Published `abi-worker` protocol revision.

## (g) `owned-tool-host` (ABI Phase 5)

- **Requester:** `owned-tool-host`
- **Defect:** Tool-runtime ownership in `abi-agent-host` / `abi-agent-runtime` (structured tool-call parse, schema validation, loop driver, MCP/ACP client sessions).
- **Abbey consumer:** Abbey policy/`ToolRuntime` trait + fixture path until the sibling lands; Task 18 waits on the pin.
- **Pin update:** Reviewed ABI tool-runtime APIs.

## (h) `dependency-security-remediation` (GLib)

- **Requester:** `dependency-security-remediation`
- **Defect:** Consumer-strict / historical dependency audit failures tied to GLib advisory path.
- **Abbey consumer:** Local gate already recorded (`local_gate_execution=passed`); remaining channels need upstream/native hosts.
- **Pin update:** GLib advisory upstream path + republish pins as required.

## Donald step

- [ ] Send/approve each request to `../abi` / `../wdbx` owners.
- [ ] Append acknowledgement links/dates below.

### Acknowledgements

_(none yet)_
