# Dependency extension and Kafka roadmap

This is an implementation roadmap, not a description of a released plugin
API. It records the planned route from Git dependencies to a separately
maintained Kafka binding. Syntax and contracts not yet implemented are not
final. See [Git package metadata](packages.md),
[Native extension prototype](native-extensions.md), and
[Background jobs](background-jobs.md) for current behavior.

## Current foundation

- Experimental Git dependencies support pinned commits, a lockfile, transitive
  dependencies, integrity checks, and optional consumer-selected OpenPGP
  signatures. Installation does not run package scripts. `deps info` can inspect
  transitive alias paths after validating their cached parent chain; it does
  not reverify signatures or grant activation authority. Optional
  `--require-signed` rejects unsigned edges during an installation or update;
  repeated `--trusted-signer` flags additionally restrict all edges to a
  consumer-provided set. Neither policy is persisted or authorizes binaries.
- An experimental native-library ABI and host exist only as Rust primitives.
  No dependency can currently load a library or contribute a Rune builtin,
  app type, CLI command, or `@Kafka`.
- A Rust-only dedicated-thread adapter keeps native instance creation, calls,
  and destruction thread-affine without blocking Tokio workers. It is not yet
  connected to application lifecycle, package activation, or cancellation of
  in-flight native calls.
- An experimental Rust-only action registry validates explicit names and
  dispatches JSON requests to attached workers. It is not package
  authorization, Rune integration, or a stable connector protocol. Its host
  limits serialized native configuration, request envelopes, and responses
  to 8 MiB each; a Kafka connector will still need its own broker- and
  configuration-specific message limits. Different owners can run concurrently,
  but one owner's calls remain serialized; a blocking consumer call could delay
  publishing on the same worker.
- The separate public [vectrune-kafka prototype](https://github.com/davethomas11/vectrune-kafka)
  exists. Its initial ABI handshake can be exercised by the Rust host, but it
  has a separate Rust-only plaintext producer tested with a librdkafka mock
  cluster and a local single-node Apache Kafka 4.0.1 broker (acknowledged
  send/readback and unavailable bootstrap). The native ABI has no broker connection:
  `kafka.publish` and `kafka.poll` return explicit errors. It is not an
  operational Vectrune connector; TLS/SASL and consumers remain future work.
- A Rust-only verifier can snapshot artifact bytes against a caller-provided
  SHA-256 pin and OS/architecture, with a size bound. A Rust-only package
  inspector can select that snapshot from a locked dependency after checking
  its parent chain, without rechecking signatures. These path-based checks
  are not atomic against concurrent filesystem mutation. It does not load or
  authorize code, establish package provenance, protect a later path-based
  load, or verify dependent libraries.
- REST and GraphQL have experimental supervised background jobs. Their
  fail-closed execution subset is not a general handler or acknowledgement
  contract. Jobs can perform bounded JSON GET requests, but cannot yet send
  message bodies with outbound HTTP requests. Failure defaults to stopping the
  service.

## Milestones

1. **Trust and activation contract.** Define explicit consumer authorization,
   dependency and transitive trust policy, contribution naming and collision
   rules, version and host compatibility, and revocation/update behavior.
   Installation must remain inert; activation and loading must be explicit.
   Specify how the consumer verifies the exact native artifact, not just its
   source, how platform-specific binaries and dependent libraries are
   selected, and how verification remains valid at load time. Reject
   mismatches before executing native code.
2. **Extension host and lifecycle.** Implement and test a versioned,
   capability-scoped package-to-host interface for contributions, with
   deterministic discovery and diagnostics. Integrate initialization,
   serialized or otherwise documented concurrency, failure propagation,
   bounded/cooperative shutdown, reload, and library lifetime. Native code
   remains unsandboxed even with these controls. Cover missing, incompatible,
   tampered, unauthorized, and failing extensions across supported platforms.
3. **Reliable handler execution.** Continue converging Rune and `.vect`
   execution around shared components with explicit error and control-flow
   outcomes. Define what makes a handler successful, how cancellation and
   partial effects are reported, and which commands are safe for message
   handling. Do not equate the current restricted job executor or generic
   `StepOutcome` with a complete acknowledgement guarantee.
4. **Separate Kafka dependency.** Extend the public Kafka prototype once its
   package and host contract can be exercised as a dependency. Implement
   configurable producers and consumers for REST, GraphQL, and other supported
   native services, including plaintext and TLS/SASL configuration. Expose
   extension-provided Rune integration; exact syntax is still to be designed.
   Do not publish a nonfunctional package as an operational connector.
5. **Broker-backed verification and guidance.** Exercise real broker
   connectivity, TLS/SASL where configured, failures, rebalance, shutdown,
   retries, offset commits, redelivery, and producer delivery outcomes. Provide
   runnable REST and GraphQL examples, installation and trust instructions,
   configuration reference, troubleshooting, and platform-specific build and
   distribution instructions. Record which broker/security configurations
   were actually tested.

## Delivery and security boundaries

The intended workflows include HTTP request → Kafka producer → topic, and
topic → consumer → outbound HTTP request or database write. A route may publish
directly and await a producer outcome, or hand work to a background worker via
a queue. Neither route-to-queue handoff nor the queue itself exists yet.
Queue durability, capacity and backpressure, shutdown and cancellation,
failure reporting, and the HTTP response point must be explicit. An in-memory
queue can lose accepted work on crash and must not be presented as durable; a
durable queue or transactional outbox needs its own persistence and recovery
contract. Direct publishing can still have an uncertain outcome on timeout.

Consumer offset commits must be tied to a defined processing outcome and
partition ordering; crashes and rebalances can cause redelivery. At-least-once
delivery therefore requires handlers to tolerate duplicates. Kafka-to-Kafka
exactly-once workflows require transactions and compatible consumer isolation;
external database or HTTP effects are not automatically transactional. Producer
timeouts can leave delivery uncertain. These are design requirements, not
current guarantees.

A matching signature authenticates the configured signer for the signed Git
object; it does not prove identity, make code safe, or authenticate a locally
built binary. Native libraries and their dynamic dependencies run with the
process's privileges, and verification alone is not sandboxing. Secrets must
not be written to logs or embedded in example configuration.

The host and connector must also support future extension categories without
assuming every dependency is Kafka-specific. Exact capability isolation,
artifact distribution, trust policy, and connector configuration remain open
design work.
