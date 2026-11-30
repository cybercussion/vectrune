# Dependency extension and Kafka roadmap

This is an implementation roadmap, not a description of a released plugin
API. It records the planned route from Git dependencies to a separately
maintained Kafka binding. Syntax and contracts not yet implemented are not
final. See [Git package metadata](packages.md),
[Native extension prototype](native-extensions.md), and
[Background jobs](background-jobs.md) for current behavior.

## Current foundation

- The Git dependency manager installs and verifies locked source without
  running native code. Bare `pkg:` imports read the package's native manifest.
- The console approves an operator-reviewed library for a project and owner.
  REST startup verifies its digest and compares the library's description
  with the manifest before starting instances. The Kafka repository owns
  `@Kafka`, `kafka.publish`, producer configuration, and delivery classification.
- The Orders API example supports direct publishing and in-memory receiver
  queues. Core `verify` validates order bodies, including nested arrays.
  Receiver handlers use the Rune evaluator and can call any imported package
  command with an active instance. A plaintext `@KafkaConsumer` can bind a
  receiver to consume one record at a time and commit after successful handling.
- The shared-library loader serializes each instance's calls on a dedicated
  thread. The host supervises worker shutdown and conservatively distinguishes
  acknowledged, failed, and uncertain execution outcomes.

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
   package and host contract can be exercised as a dependency. Extend plaintext producers and consumers with TLS/SASL. Validate
   consumer group behavior with multiple members and plan support for other native services.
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
a queue. The experimental REST CLI supports direct publishing and route-to-queue handoff
through the native package contract.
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
