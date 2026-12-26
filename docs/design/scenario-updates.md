# Scenario content updates

`PUT /scenarios/:id` corrects a scenario's Given/When/Then text and optional
flow-step anchor while preserving its identity. The request requires nonempty
string fields `given`, `when`, and `then`.

The optional fields `belongs_to_flow_id` and `covers_flow_step` each accept a
string or null. Omission retains the stored value; null clears it. When a
request contains either field, validation applies to the merged pair: both
values are null, or both identify an existing flow and one of its steps. The flow belongs to the scenario plan's project.
The step is the canonical decimal string of a `FlowStep.idx` value, so `"1"`
identifies step 1 and `"01"` does not. Plan target-flow membership is not
required. `POST /scenarios` applies the same anchor integrity rules. Plan import
stores scenarios as exported, including anchors that predate these rules.

An immediate database transaction reads the stored scenario, merges the
optional fields, validates the complete content, and writes the GWT, anchor,
and update timestamp together. Invalid input leaves the row unchanged. The
operation does not replace the row or alter status, retirement, claims,
provenance, dependencies, creation time, or related history. Missing scenarios
and flows return not-found errors; invalid GWT, incomplete pairs, cross-project
flows, and nonexistent steps return validation errors.

The response is the stored scenario and the daemon publishes
`scenario.updated` after the transaction commits. GWT-only requests preserve
the anchor without revalidating it, so a scenario stored with an incomplete or
stale anchor can still have its text corrected. To clear an anchor, send both
anchor fields as null.

`crates/daemon/tests/http_scenario_anchor.rs` covers merged-field semantics,
atomic rejection, identity and history preservation, and creation integrity.
Repository tests in `crates/db/src/repo/scenario.rs` cover text corrections on
anchors stored before validation.
