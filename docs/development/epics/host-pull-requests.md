# Pull requests through the host

[Issue #30](https://github.com/multibox-sh/multibox/issues/30)

A repository sandbox currently gets a GitHub token with enough access to merge
a PR or publish a release. Move publication to the host. The agent prepares a
PR, the user reviews it locally and can send comments back, and the host
publishes the version the user approves with their existing GitHub login.

## Scope

- In the sandbox, `mbox pr create --title … --body-file … [--draft]` queues the
  current branch. `mbox pr update` queues a new version of the same proposal,
  including changes to its title or body. `mbox pr list` shows branches, their
  bases, their status and any filed PR. A sandbox can prepare several
  independent PRs and can use another proposed branch as a PR's base.
- On the host, the user can list proposals across sandboxes or filter by
  sandbox. `mbox pr review` opens the selected version in a locally installed
  `tuicr`. The agent can read the user's local feedback with
  `mbox pr read-comments`. The user can also reject a queued proposal.
- **Running `mbox pr file` is approval.** The user can file directly. Filing
  identifies the exact commits, base, title, body and draft status being
  published. If the agent queues an update while the user is reviewing or
  filing, the host keeps the versions distinguishable so the newer one cannot
  silently replace the user's selection. Filing an update publishes it to the
  existing PR.
- Each repository is configured to push branches either to the registered
  repository or to a fork. File ordinary GitHub PRs from the bottom of a chain,
  each upper PR targeting the preceding branch. Filing an upper PR before a
  lower PR has been filed returns an error identifying the prerequisite,
  before any push. A filed parent can still be open when its child is filed.
  Queuing and local review can proceed for the whole chain.

  | Push destination | First PR | Second PR |
  | --- | --- | --- |
  | Registered repository | `upstream/A` into `upstream/main` | `upstream/B` into `upstream/A` |
  | Fork | `fork/A` into `upstream/main` | `fork/B` into `fork/A`, a PR in the fork |

- `mbox pr select` provides an interactive list with review, file and reject
  actions. A sandbox's Kitty window opens a host pane running the selector
  when proposals appear. The same commands are usable from an ordinary
  terminal.
- Public repositories can be cloned and fetched anonymously. An optional
  read-only token supports private repositories.
- Queued versions and review comments survive a stopped sandbox and are
  removed when it is deleted. Filed PRs stay on GitHub.

## Research findings

- The daemon already authenticates a sandbox, records its repository and
  reconciles state by OpenShell sandbox ID. Its JSON request lines are limited
  to 64 KiB, which a Git bundle can exceed. [Registry](../../../src/daemon/registry.rs) · [Protocol](../../../src/daemon/protocol.rs)
- Sandbox creation currently attaches the repository's `github-rw` provider,
  the entrypoint runs `gh auth setup-git` before cloning, and the base policy
  permits Git pushes.
  [Sandbox creation](../../../src/sandbox.rs) · [Entrypoint](../../../containers/sandbox/entrypoint.sh) · [Policy](../../../src/feature.rs)
- With this sandbox's configured token, `gh api repos/cli/cli/issues/10093`
  read a public dependency issue. With both token variables removed and an
  empty CLI configuration, both `gh api` and `gh issue view` asked for a login
  (gh 2.104.0). Agent instructions need a tested way to read a public issue
  in a tokenless sandbox.
- `tuicr` 0.30.0 accepts a revision range and exposes local comments through
  `tuicr review comments --session`. GitHub can offer to turn eligible chains
  of ordinary PRs into a native stack. Its native stacks require all branches
  to be in one repository. [GitHub stack creation](https://docs.github.com/en/pull-requests/how-tos/create-pull-requests/creating-stacked-pull-requests)

## Open questions and decisions

- Settle the repository setup CLI when designing the filing step. `mbox repo
  add --fork` is the proposed spelling. In fork mode, decide how to select an
  existing fork or offer to create one. Settle the spelling for selecting a
  proposal's base with the sandbox commands.
- The agent supplies the PR text and the user can review it before filing.
  Whether the host should also let the user edit that text is open.
- Follow-ons include `pr review --since-last`, distributing `tuicr` in a
  container, and a warning when deleting a sandbox with unfiled proposals.
  Sandbox archives should include the queue and its Git objects. Archiving
  belongs to [#37](https://github.com/multibox-sh/multibox/issues/37). GitHub
  comments and issue filing belong to [#69](https://github.com/multibox-sh/multibox/issues/69).

## Plan of work

### Step 1 - Queue versioned proposals

Add the sandbox create, update and list commands and the host list command.
Transfer a size-limited Git bundle separately from the JSON request over the
authenticated daemon connection and bump the protocol version. Resolve the
repository from the sandbox registration and fetch its upstream objects into
a host bare repository.
Verify bundle prerequisites, the single proposed tip, object integrity and
ancestry against the recorded base. Keep private refs for queued versions,
including a child's parent revision. Preserve the objects needed for pending
reviews across daemon restarts. Exercise two independent branches, a chain,
an interrupted update, and deletion followed by reuse of the sandbox name.

### Step 2 - Review locally and return comments

Implement host review and reject, and sandbox read-comments. Show the PR text
and the diff from the proposal's recorded base to its tip, so reviewing a
child shows just its layer. Associate the review session and its comments
with that version. Verify that host-side review can display repository content
without running repository-provided programs and that feedback is still
identifiable after the agent queues a revision.

### Step 3 - File approved versions on GitHub

Add direct and fork destinations to repository setup. Use host Git and the
user's existing `gh` login to push the selected tip to a host-chosen branch
and create or update the ordinary PR. Record its repository, number and URL.
Check the lower PRs before pushing a child. Surface a changed parent that
affects the diff the user is filing. Handle retries after a successful push
or PR creation, and detect unexpected remote branch changes before replacing
a previously filed tip. Exercise both rows of the table and an update queued
during filing.

### Step 4 - Switch sandbox GitHub access to read-only

Make the repository provider optional and replace the read/write profile with
a read-only one. Ensure newly created sandboxes can only attach a read-only
repository provider, including on hosts with an old provider. Update Git
policy, clone setup, agent instructions and Getting Started together. Check
an anonymous public clone and fetch, a private clone with a read-only token,
and an anonymous REST GET for `/repos/{owner}/{repo}/issues/{number}` in a
public dependency. Document the working command and verify the resulting
sandbox policy excludes pushes and API writes.

### Step 5 - Select proposals interactively

Build the host selector on the same list, review, file and reject operations.
Show dependencies and queued updates, refresh when proposals change, and keep
the selected version identifiable when returning from review.

### Step 6 - Open the selector in Kitty

Connect the selector to the sandbox window lifecycle. Exercise the first
proposal arriving in an open window, reattaching to a sandbox with queued
work and repeated updates in a window that already has a selector. Update
the terminal guide and add command reference entries alongside each CLI change.
