# Native extension prototype

Vectrune has an **experimental Rust-library** native shared-library host prototype
([`src/native_extensions.rs`](../../src/native_extensions.rs)). It is not
connected to the CLI, package manager, Rune execution, or application
lifecycle. Installing a dependency cannot load a library or enable `@Kafka`.
The interface is subject to change and is not a supported plugin API.

The prototype uses the C-compatible declarations in
[`native/extensions/v1.h`](../../native/extensions/v1.h). It verifies the ABI
version and required symbols, then creates a library-owned instance. Calls
accept and return UTF-8 JSON with an explicit status. The extension owns
response buffers and frees them; the host retains the library until the
instance is destroyed. An individual instance is called serially. Serialized
configuration and request JSON are each limited to 8 MiB, including JSON
escaping and the action envelope. Oversized configuration is rejected before
loading the library; oversized requests are rejected before invoking the
extension. The original JSON value is already in memory and this limit is not
a total process-memory bound. Responses larger than 8 MiB, null buffers and
invalid JSON are rejected. Initialization
and invocation failures return errors for nonzero statuses. Their responses
are available to callers through typed errors but are omitted from formatted
errors to reduce accidental secret disclosure.
Calls through the low-level host are synchronous and may block. The
experimental Rust-only `NativeExtensionWorker` adapter loads, invokes, and
destroys one instance on a dedicated OS thread, serializes calls, and uses a
single-slot queue so a blocking call does not block Tokio worker threads.
Concurrent callers can wait to enter that queue; their pending requests are
not globally bounded by the queue size. Callers must bound their own concurrency.
Explicit shutdown closes admission and waits for instance destruction; a
blocking call or destructor can delay it indefinitely. Cancelling a call does
not stop a native operation already started or roll back its effects. A
cancelled queued call is skipped if its cancellation is observed before the
call starts, but cancellation can race with execution. Cancelling startup does
not stop loading already in progress. Dropping the adapter requests cleanup
but does not wait or report cleanup failures; use explicit shutdown to observe
completion. This is not integrated into application supervision or watch
restart and does not provide hard cancellation or process isolation.

The Rust-only `native_actions` prototype prevalidates caller-provided action
declarations before loading libraries. It rejects duplicate owners and actions,
invalid `namespace.action` names, known builtin names, and additional names
reserved by the caller. A registry attaches one worker per declared owner and
refuses calls until all owners are attached. A call sends the worker a JSON
envelope `{"version":1,"action":"sample.publish","input":{...}}` and returns
the successful JSON response body; nonzero status remains an error. This
envelope is an experimental host convention, not a stable package protocol.
Calls routed to different owners can proceed concurrently; calls on the same
owner's worker are serialized. A slow call therefore still blocks every other
action on that owner, which matters if a future connector shares one worker
between polling and publishing. Explicit registry shutdown closes all attached
workers concurrently and waits for their destruction; cancelling shutdown
requires retrying it. Rust's exclusive borrow for shutdown means active call
futures must finish or be dropped before shutdown can begin; dropping a call
does not stop a native operation already started. Failed attachment returns
the worker to the caller for cleanup.

These registrations are not authentication or authorization: callers must
independently authorize the exact library and its dependencies before loading.
The prototype does not verify binaries, discover package actions, register
Rune builtins, supervise a service, or isolate native code. A declared action
name is not a security boundary; native code can perform any operation
available to the host process.

The Rust-only `native_artifact::verify` primitive reads an inert byte snapshot,
checks a caller-supplied SHA-256 pin, exact current Rust OS/architecture names,
and an explicit size limit up to 128 MiB. It neither loads the bytes nor
authorizes code. The Rust-only `packages::inspect_native_artifact` can select
an explicit relative path from a locked direct or transitive dependency,
checking the cached package and each parent declaration before taking a
snapshot with a consumer-supplied pin. It does not reverify Git signatures or
enforce the installation's signer policy. Cached-tree and artifact checks are
path-based and not atomic against concurrent filesystem changes; package
membership and provenance are therefore not security guarantees. A digest
supplied by the package itself is
not independent consumer approval. The snapshot does not prove that a later
path-based load will use the same bytes, validate binary format or ABI, or
authenticate dynamic dependencies. No CLI, package installation, or runtime
activation uses these primitives yet.

Native code is **not sandboxed**: loading a library can execute code before
its entry points are called, with all the host process's privileges. ABI
version checks do not make an untrusted library safe. Only trusted libraries
may be loaded. The library must not allow exceptions or panics across the C
boundary and must join its own threads before instance destruction.

The test fixtures in `tests/fixtures/native_extension.rs` and
`tests/fixtures/native_extension.c` exercise the current host boundary; they
are not package-authoring examples or a Kafka connector. The separate
[vectrune-kafka prototype](https://github.com/davethomas11/vectrune-kafka)
can exercise the Rust ABI host but does not connect to a broker: publish and
poll return errors, and the dependency is not usable from Rune. Its separate
Rust-only plaintext producer has mock-cluster and single-node Apache Kafka
4.0.1 plaintext send/readback coverage, and is not connected to this ABI.
Future work must define explicit activation, package-to-binary integrity,
platform distribution, lifecycle supervision, and a Rune-facing contract
before native extensions are usable. Kafka delivery, offsets, transactions,
and authentication are not implemented by this prototype.
See the [dependency and Kafka roadmap](dependency-kafka-roadmap.md) for the
remaining milestones and security boundaries.

The experimental task supervisor in `src/service_supervisor.rs` now powers
limited REST and GraphQL background jobs; see
[Background jobs](background-jobs.md). It does not provide Kafka retry,
acknowledgement, or delivery semantics.
The experimental `core::execute_steps_outcome` Rust API separates ordinary
completion, explicit HTTP-style responses, and directly surfaced builtin
failures, without using implicit final values as success responses. This is
not yet a reliable job or message acknowledgement contract: some builtins
return success-shaped fallbacks, and unknown commands may only be logged.
Existing HTTP execution retains its response conversion and final-value behavior.
User-defined function dispatch now propagates directly surfaced builtin
failures to the caller rather than discarding them; explicit responses from
functions remain function values. Arithmetic operands now propagate builtin
failures and explicit responses, but operand probing and other existing
expression semantics are not yet a strict, side-effect-safe execution contract.

The `core::strict_steps::StrictSteps` prototype compiles a
whole sequence before running it and rejects unsupported syntax. Its current
subset is intentionally small: `log "quoted message"`,
assigned or unassigned `parse-json`, assigned `to-string` and `fetch-json`
with existing source paths, and object/array assignments using the
shared portable expression evaluator, as well as simple literal and path
assignments using Rune's resolver. It requires the JSON source to resolve
to a string, reports parsing failures, and checks all assignment targets
against `@Values` before executing. Nested blocks, functions, standalone arithmetic,
HTTP responses, and all other builtins are rejected. Context updates and
logging before a later runtime error are not rolled back; this is not a
transaction or a Kafka offset acknowledgement mechanism. `@BackgroundJob`
uses this subset rather than the permissive HTTP executor.
The host must process and report each task outcome; it can request cooperative
shutdown and abort tasks after a grace period. Tokio aborts require tasks to
yield, so blocking or non-yielding tasks can prevent shutdown from completing.
The experimental interval helper runs immediately, waits a fixed delay after
each completion, does not overlap runs, and propagates errors without retry.
Shutdown waits for the current invocation unless its task is forcibly aborted.
