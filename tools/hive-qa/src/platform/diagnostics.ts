// The same closed error vocabulary applies to CLI envelopes and diagnostic events.
export const shareableErrorCodes = new Set([
  "INTERNAL_ERROR",
  "INVALID_ARGUMENT",
  "INVALID_CONFIG",
  "AMBIGUOUS_SCOPE",
  "CONTEXT_LIMIT",
  "NOT_FOUND",
  "INVALID_RECORD",
  "INVALID_TRANSITION",
  "BLOCKED",
  "INCOMPATIBLE_POLICY",
  "SCHEMA_INCOMPATIBLE",
  "CONSTRAINT_VIOLATION",
  "ALREADY_EXISTS",
  "REQUEST_CONFLICT",
  "ALREADY_CLAIMED",
  "CLAIM_CONFLICT",
  "CLAIM_MISMATCH",
  "STALE_REVISION",
  "STALE_CURSOR",
  "CONCURRENT_CHANGE",
  "LOCK_BUSY",
  "DIRTY_CONFLICT",
  "UNAUTHORIZED",
  "AUTHORITY_UNVERIFIED",
  "RUNTIME_UNAVAILABLE",
  "OBJECT_UNAVAILABLE",
  "POLICY_UNAVAILABLE",
  "IO_ERROR",
  "NOT_IMPLEMENTED",
  "UNKNOWN_WRITE_OUTCOME",
  "COMMIT_UNCERTAIN",
]);

const stages = new Set([
  "parse",
  "authorization",
  "operation",
  "configuration",
  "target",
  "runtime",
  "tools",
  "connect",
  "snapshot",
  "database",
  "validation",
  "workflow",
  "receipt",
  "write",
  "commit",
  "confirmation",
  "recovery",
]);
const callers = new Set(["operator", "agent"]);
const uncertain = new Set(["COMMIT_UNCERTAIN", "UNKNOWN_WRITE_OUTCOME"]);

function diagnostic(raw: Buffer, line: number) {
  if (!raw.length || raw.length + 1 > 4096) return;
  const value = JSON.parse(
    new TextDecoder("utf-8", { fatal: true }).decode(raw),
  );
  if (value?.event !== "hive.diagnostic" || value.version !== 1) return;
  const {
    invocation_id,
    stage,
    caller,
    outcome,
    error_code,
    elapsed_us,
    response_written,
  } = value;
  if (
    typeof invocation_id !== "string" ||
    !/^[a-f0-9]{16}$/.test(invocation_id) ||
    !stages.has(stage) ||
    (stage === "parse" ? caller !== undefined : !callers.has(caller)) ||
    !Number.isSafeInteger(elapsed_us) ||
    elapsed_us < 0 ||
    typeof response_written !== "boolean"
  )
    return;
  if (outcome === "success") {
    if (error_code !== undefined) return;
  } else if (
    !shareableErrorCodes.has(error_code) ||
    outcome !== (uncertain.has(error_code) ? "uncertain" : "failure")
  )
    return;
  return {
    line,
    invocation_id,
    stage,
    caller,
    outcome,
    error_code,
    elapsed_us,
    response_written,
  };
}

// Never echo arbitrary stderr, even on malformed or newer event formats.
export function diagnosticSummary(stderr: Buffer) {
  const events = [];
  for (let start = 0, line = 1; start < stderr.length; line++) {
    const lf = stderr.indexOf(10, start);
    if (lf < 0) break;
    const raw = stderr.subarray(start, lf);
    start = lf + 1;
    try {
      const event = diagnostic(raw, line);
      if (!event) continue;
      if (events.length) return { events: [], ambiguous: true };
      events.push(event);
    } catch {
      // Ordinary stderr can include invalid JSON or non-UTF-8 bytes.
    }
  }
  return { events, ambiguous: false };
}
