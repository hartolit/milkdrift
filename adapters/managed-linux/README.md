# Managed Linux adapter

Use this adapter when an approved working environment or model service must outlive its creating
invocation. `LinuxManagedPlatform` implements capability-host's resource lifecycle through rootless
Podman and systemd/Quadlet. The daemon composes it with the same redb inventory used for local and
serving acceptance. Core runtime code sees exact resource bindings and execution facts, not Linux
commands.

`LinuxRecipe` supplies workload-independent finite images, limits, networking and model inputs.
`ProtectedServiceRecipe` additionally fixes a candidate verifier, target policy and isolated service.
Only managed publication can replace that service’s candidate; the separate worker emits immutable
stdout artifacts when `stdout_artifact` is true. `ManagedWorkerAdapter` owns temporary task containers through physical removal;
`ManagedModelAdapter` preserves the existing model adapter's prepared bytes and adds the durable
service dependency. Systemd owns persistent servers. The adapter never mounts manager state or
engine sockets into the worker and never removes shared inputs or external attachments.

Select a verified managed worker and its installation generation in the project's Podman settings
to run `workspace.execute` in the attached folder. Its required `command` input takes a bounded
JSON object, or that object's JSON text in the editor. For example, `{"argv":["/usr/bin/cat","README.md"]}`
reads a file with an executable from the approved image. The worker publishes `worker_result`
with bounded output and exit status. Add `"stdout_artifact":true` for a separate `stdout` artifact.
Standalone invocations still use the installation's owned `/workspace` volume.

An attached worker starts in `/project` with `HOME=/tmp`. The whole folder is read-only unless
the project permits changes and the task explicitly requests write access. The daemon must own
the directory under its primary group and have the selected access. The worker maps that user
and group to a non-root identity without changing ownership or relabeling the folder. Choose a
directory separate from the daemon executable, manager state and Podman storage. A trusted worker
image can read every accessible file in the selected folder, including credentials left there.

An operator can approve an image with the [temporary build helper](../../tools/project-worker/README.md#build-without-leaving-files-in-the-project)
by setting `temporary_builds` in the recipe. A command with `"temporary":true`
then gets a read-only project mount and runs in a writable copy under
`/tmp`. The worker reports this choice in `worker_result`. Output files
disappear with that container. The task retains its original path claim
through cleanup. An ordinary edit still uses the selected project access.

The daemon configures `ManagedWorkerAdapter::with_project_pin_helper` with its own executable.
The adapter checks the created container's identity, command, lifetime, user mappings and bind
options before start. A private mount namespace lets the helper bind an open descriptor for the
accepted directory and verify its identity again. Only that start sees the temporary source. If
the host cannot supply this mechanism or the folder changes identity, the attachment fails.
The task holds both the native path claim shared with host writers and the managed resource use.

Failed helper observation has a bounded force/reap allowance and returns unconfirmed cleanup to
the caller. Worker execution attempts container removal after both ordinary errors and observation
panics. A failed removal retains the durable resource use for recovery; releasing the creator's
registration only permits the recovery fence to inspect the container, and does not prove it absent.

A worker's prepared duration includes its task timeout and the finite helper deadlines for
creation, verification, removal and absence inspection, including each helper's force/reap wait.
Managed model calls preserve the model adapter's local HTTP deadline. Neither deadline proves
physical quiescence; failed cleanup retains the managed hold and the workflow reservation.

Start with [managed operations](../../docs/operations/managed-linux.md) and the
[maintained inputs](../../examples/managed-linux/README.md). Unit/contract tests exercise strict
readers and the semantic/persistence boundary; `linux_mechanism` is an explicitly gated real-host
lane. Deterministic fake-platform results do not qualify OS enforcement, Vulkan or reboot recovery.

Independent resource evaluation and publication remain available through the CLI. A passed finite
HTTP evaluation is distinct from publication intent, verified service state, task success and
general application correctness. The retired workflow-backed method engine is not required for
these managed-resource guards.

The generic lifecycle adapter cannot declare one overall platform-operation deadline. Finite
workflow and serving admission therefore refuse it before adapter entry. Lifecycle conformance
tests still exercise its reporting and cancellation mechanics with an authorized test context;
a separate production serving test verifies this refusal and zero platform effects. Administrative
resource commands continue through `ManagedResources`, with their own authority and durable receipts.
