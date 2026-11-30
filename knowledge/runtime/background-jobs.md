# Background jobs (experimental)

Source builds can run `@BackgroundJob/name` alongside native REST and GraphQL
servers. Try `vectrune examples/api/background_jobs.rune`, then visit
`http://127.0.0.1:3000/health`. Scheduled jobs run in native HTTP apps. Lambda, browser, and test-only
routers lack background-job execution. Lambda rejects a document containing `@BackgroundJob` and returns a
startup error in its handler response. REST also supports [receiver jobs](#receiver-jobs).

```rune
@BackgroundJob/heartbeat
mode = interval
interval_ms = 5000
on_failure = stop
run:
    log "Background heartbeat"
```

For scheduled jobs, `mode = once` runs one time. `mode = interval` runs immediately and
then waits `interval_ms` after each completed run. `interval_ms` is required
for interval mode, forbidden for once, and must be an integer from 1 to
86,400,000 milliseconds. Runs of the same job do not overlap.

`on_failure` may be `stop` (the default) or `continue`. `stop` reports the
failure, stops the application or multi-app group, and exits nonzero.
`continue` reports the failure and **stops that job permanently**, leaving the
server and other jobs running. Neither policy retries a failed job.

The scheduled job `run:` subset accepts JSON-quoted `log`,
assigned or unassigned `parse-json`, `verify source as Schema into target`,
assigned `to-string` with one dotted
source path, assigned `fetch-json`, and assignments whose expressions start
with an object `{` or array `[`. Assignments also accept finite numbers,
double-quoted strings, `true`, `false`, `null`, and dotted value paths. Object
and array expressions use Rune's shared portable expression evaluator; simple
values use the same path, literal, and numeric assignment behavior as Rune
`run:`. Builtin names cannot be used as simple value paths in jobs. For example:

```rune
@Values
raw = "{\"message\":\"hello\"}"

@BackgroundJob/example
mode = once
run:
    payload = parse-json raw
    message = payload.message
    report = { message: message, tags: ["example", "ready"] }
    report_text = to-string report
    log "Message: {report.message}"
```

The source must resolve to a JSON string and parsing errors fail the job.
`parse-json` defaults its source to `body`; unassigned calls write the parsed
value to `body`, while assigned calls write to the specified target. Both
also set `___last_exec_result___`, as in Rune. Unlike the legacy Rune executor,
jobs fail if the source is missing or not a string. `body` cannot be the
unassigned target if it is declared in `@Values`; no `parse-json` call is
allowed if `___last_exec_result___` is declared in `@Values`.
`log` also writes `___last_exec_result___` and is rejected if that name is
declared in `@Values`. Assigned `to-string` requires exactly one existing
source path: strings remain unchanged and other JSON values are serialized.
Unlike legacy Rune execution, a missing source fails the job rather than
turning the path into a literal string. It does not update
`___last_exec_result___`. For JSON string encoding specifically, note that
`to-string` leaves strings unquoted.

`verify` parses a JSON string and validates the specified schema, including
nested schemas and arrays, before writing the target. Missing or invalid
schema definitions and read-only targets fail job validation before jobs start;
invalid JSON, invalid data, or a missing/non-string source fail the job at
runtime. Unlike a REST route, a job failure is not an HTTP response. The
source and `___last_exec_result___` are unchanged unless explicitly targeted.
See [Verify JSON against a schema](../language/core-language.md#verify-json-against-a-schema).

Jobs can perform a bounded HTTP GET and parse a successful JSON response:

```rune
@Values
status_url = "http://127.0.0.1:3000/status"

@BackgroundJob/check
mode = once
run:
    options = { timeout_ms: 3000, max_body_bytes: 4096 }
    status = fetch-json status_url options options
    log "Status: {status.message}"
```

Run the complete local example with `vectrune examples/api/background_fetch.rune`.
The assigned form takes a dotted URL path and an optional dotted options path;
literal URL arguments, unassigned calls, `fetch`, `then`, and `catch` are not
supported in jobs. It uses the same GET, redirect, header, timeout, and response
size rules as [fetch-json](fetch.md). Non-2xx, invalid JSON, invalid options,
and network errors fail the job without updating the target or
`___last_exec_result___`; success writes both. Both targets must be writable.
The host can reach network addresses available to the process, including
internal addresses and redirects: do not use untrusted URLs or assume network
isolation. Requests are not retried. Shutdown waits for an active request only
within the service's grace period, after which it can be cancelled; cancellation
does not undo effects at the remote server. A forced abort of a default `stop`
job is reported as a failure and can make shutdown exit nonzero.

Targets are simple names and cannot overwrite `@Values`. Each invocation gets
a fresh context seeded from `@Values`; request context, job-to-job state, and
results from previous intervals are not available. Unsupported commands,
arithmetic, functions, HTTP responses and conditional blocks fail validation
before jobs start. Object and array syntax is checked before any job starts;
missing variables and other evaluation errors fail the job at runtime without
replacing its assignment target. As in other portable expressions, a missing
object member and non-finite arithmetic can evaluate to `null` rather than
failing inside object/array expressions. By contrast, a missing simple value
path fails the job. These expressions are not a validation or message acknowledgement
contract. Do not put secrets or sensitive payloads in logs.

Scheduled job configuration is validated before listeners and router initialization in
single- and multi-app mode. All listeners must bind and routers must initialize
before jobs start. A surfaced REST `@App run` failure or response with status
400 or above prevents jobs in that app from starting; the existing `@App run`
executor is not strict and may still hide some errors. In a multi-app group,
job failure with `stop` stops the entire group. Ctrl-C and watch restart request
shutdown, wait up to two seconds, then abort remaining tasks. Tokio aborts
require tasks to yield; blocking/non-yielding native code cannot be forcibly
stopped safely. Watch mode starts new jobs on each restart; once jobs therefore
run again. A process crash can interrupt a job at any time.

No side effects are rolled back when a later step fails. This is not a
transaction, durable scheduler, queue, retry system, or delivery guarantee.
Avoid depending on exact execution timing. See `src/background_jobs/mod.rs`,
`src/core/strict_steps.rs` and `tests/background_jobs.rs`.

## Receiver jobs

A native REST app can expose an in-memory queue using `mode = receiver`.
`onreceive(event):` runs once for each accepted event in a fresh Rune context
with `event` and the app's `@Values`. The handler uses ordinary Rune steps,
including assignments, conditionals, core builtins, and imported package
commands. Unknown commands and surfaced errors fail the job.

```rune
@BackgroundJob/audit
mode = receiver
onreceive(event):
    log "Received {event.id}"
```

From a REST route, use `id = background.audit queue event` to enqueue a
context value and `status = background.audit status id` to retrieve its
status. The queue command returns a UUID string. A route can return acceptance
with `respond 202 { queued: true, queueId: id }`. Full or closed queues
return 503, oversized inputs return 413, malformed UUIDs return 400, and
unknown or evicted UUIDs return 404.

Status is `queued`, `running`, `acknowledged`, `failed`, or
`delivery_unknown`. Normal completion or a successful explicit response
acknowledges the job. The status retains the most recent acknowledged native
command's receipt, if any. An oversized receipt is omitted. A native command
with an unknown outcome leaves the job in `delivery_unknown` even if a
catch function runs. A later failure after an acknowledged native call also
reports `delivery_unknown` for the overall job because earlier effects can persist.

| Setting | Default | Range |
| --- | --- | --- |
| `capacity` | 1,000 | 1–10,000 waiting events, plus one running event |
| `completed_retention` | 1,000 | 1–10,000 completed statuses retained |
| `max_input_bytes` | 1 MiB | 1 byte–8 MiB of serialized JSON |

Each receiver runs events serially. Admission and status live in memory.
Completed status records are evicted oldest-first. Normal shutdown closes
admission and drains accepted work, including work waiting on a native call.
Process crashes can lose work and status. The runtime does not automatically
retry or roll back side effects.

See the [Orders API example](../../examples/api/kafka_orders.rune) for a
receiver that calls an imported native package.

A native package source can also bind a receiver directly. Vectrune runs one
event at a time and acknowledges it to the source after successful handler
completion. The package owns offsets or other checkpoints. A source-bound job
operates without queue IDs, queue capacity, or status retention. See
[package event sources](native-extensions.md#package-event-sources) and
[the Kafka consumer example](../../examples/api/kafka_consumer.rune).
