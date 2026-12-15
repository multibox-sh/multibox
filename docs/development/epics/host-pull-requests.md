# Filing pull requests on GitHub through the host

[Issue #30](https://github.com/multibox-sh/multibox/issues/30)

A repository sandbox currently gets a GitHub token with enough access to merge
a pull request or publish a release. Move publication to the host. The agent
queues a **pull request proposal** with the commits, title and body. The user
can review the proposal locally and send comments back. Filing the approved
version opens a GitHub pull request (PR) with the user's existing login.

## Scope

- In the sandbox, `mbox pr create --title … --body-file … [--draft]` queues the
  current branch. `mbox pr update` queues a new version of the same proposal,
  including changes to its title or body. `mbox pr list` shows branches, their
  bases, their status and any resulting PR. A sandbox can prepare several
  independent proposals or use another proposal in the same sandbox as a base.
- On the host, the user can list proposals across sandboxes or filter by
  sandbox. `mbox pr review` opens the selected version in a locally installed
  `tuicr`. The agent can read the user's local feedback with
  `mbox pr read-comments`. The user can also reject a queued proposal.
- On the host, `mbox pr file` shows the selected version's title, body and
  commit shortlog and prompts for **File**, **Edit** or **Cancel**. Choosing
  File approves publication, even if the user skipped `tuicr`. Edit opens
  the proposal's title and body in the user's editor and returns to the prompt
  with the revised text. The same editor is available through `mbox pr edit`.
  The review base OID, head OID, intended base target, text and draft flag
  belong to the selected version. The filing preview uses the target as it
  exists on GitHub. An agent update arriving during review or filing cannot
  silently replace the selected version. Filing an update publishes it to
  the existing PR.
- `mbox pr select` provides an interactive list with review, file and reject
  actions. A sandbox's Kitty window opens a host pane running the selector
  when proposals appear. The same commands are usable from an ordinary
  terminal.
- Public repositories can be cloned and fetched anonymously. An optional
  read-only token supports private repositories.
- Queued versions and feedback survive a stopped sandbox. Deletion removes
  its proposals. A review session still used by another proposal remains
  available there. Filed PRs stay on GitHub.

### Filing dependent branches

Every PR opens in the registered upstream repository. Repository setup
determines where the host pushes branches. Suppose branch `A` starts from
`main` and `B` adds a second change on top of `A`.

| Where branches are pushed | PR for A | PR for B | What reviewers see on GitHub for B while A is open |
| --- | --- | --- | --- |
| Upstream | `upstream/A` into `upstream/main` | `upstream/B` into `upstream/A` | B's changes only |
| Fork (proposed) | `fork/A` into `upstream/main` | `fork/B` into `upstream/main` | The commits and changes from both A and B |

GitHub currently documents native stacked PRs as requiring every branch,
including the base, to be in the same repository. With direct pushes, MultiBox
files ordinary PRs and GitHub can offer to link the chain as a native stack.
With fork pushes, each ordinary PR targets the same upstream base and includes
all unmerged layers beneath it. [GitHub stack creation](https://docs.github.com/en/pull-requests/how-tos/create-pull-requests/creating-stacked-pull-requests)

The agent can queue the whole chain and the user can review each layer locally.
File from the bottom up in both modes. Trying to file B before A has been
filed gives an error naming A before any push. B can be filed while A is open.

The sandbox's `mbox pr list` should report the push destination even when the
queue is empty. Agent instructions should explain how to check it **before
proposing a stack**. With a fork, warn the user that upper PRs will show
cumulative changes and will need rebasing as lower PRs merge. Once A lands,
fetch the updated upstream base and rebase B by replaying only the commits
after A's old tip. This also works when A was squash-merged. Rebase any higher
layers in order. Queue B against its new upstream base with `mbox pr update`
and queue the higher layers against their rebased parents. The user can then
file the updates to the existing PRs.

## Research findings

- The daemon authenticates a sandbox using a token line capped at 256 bytes,
  records its repository and reconciles state by OpenShell sandbox ID. The
  shared JSON reader caps request and reply lines at 64 KiB and allocates as
  data arrives. [Registry](../../../src/daemon/registry.rs) · [Protocol](../../../src/daemon/protocol.rs)
- Sandbox creation currently attaches the repository's `github-rw` provider,
  the entrypoint runs `gh auth setup-git` before cloning, and the base policy
  permits Git pushes.
  [Sandbox creation](../../../src/sandbox.rs) · [Entrypoint](../../../containers/sandbox/entrypoint.sh) · [Policy](../../../src/feature.rs)
- With the multibox-scoped PAT, `gh issue view` and `gh pr view` (gh 2.104.0)
  could read a public issue and PR in another repository, including their
  conversation comments. REST calls through `gh api` also returned the PR's
  submitted reviews and inline comments. [Issue #801](https://github.com/rhel-lightspeed/linux-mcp-server/issues/801) · [PR #802](https://github.com/rhel-lightspeed/linux-mcp-server/pull/802)
- With an empty CLI configuration and no token, `gh` asked for a login.
  Outside the sandbox, an anonymous REST GET returned inline comments from
  that same PR. GitHub's primary REST rate limit for anonymous reads is 60
  requests per hour per originating IP. [GitHub REST rate limits](https://docs.github.com/en/rest/using-the-rest-api/rate-limits-for-the-rest-api)
- The prototype exercised direct and fork publication. After the parent PR
  was squash-merged, filing a revised child proposal updated its existing PR.
  [Direct child PR](https://github.com/multibox-sh/multibox-test-repo/pull/4) · [Fork child PR](https://github.com/multibox-sh/multibox-test-repo/pull/6)
- In the same checkout, two refs at the same tip reviewed from the same base
  produce the same local `tuicr` session. Version 0.31 writes the session
  slug at startup and a summary at exit to stderr. Its `review rm` command
  removes a saved session and reports if it is active.
  [TUI markers](https://github.com/agavra/tuicr/blob/v0.31.0/src/main.rs) · [Review commands in 0.31](https://github.com/agavra/tuicr/releases/tag/v0.31.0)

## Open questions and decisions

- Use *proposal* for the local object in code, protocol messages, CLI help
  and user-facing text. Introduce it as a *pull request proposal* on first
  mention in each guide or reference chapter. Reserve *pull request* and *PR*
  for the result on GitHub. GitLab calls its equivalent a *merge request*.
- Settle the repository setup CLI when designing the filing step. `mbox repo
  add --fork` is the proposed spelling. In fork mode, decide how to select an
  existing fork or offer to create one. Settle the spelling for selecting a
  proposal's base with the sandbox commands.
- Consider allowing a proposal's body to refer to another proposal in the
  same stack before its GitHub PR number is known. The agent could queue B
  with `Depends on {{pr:A}}` in its body. Once A is filed as #123, the host
  would show `Depends on #123` in B's filing preview and publish that exact
  text. The syntax and handling of unresolved references are open.
- Consider a built-in reader such as `mbox gh issue view <url>` and
  `mbox gh pr view <url> --comments` in Step 4. A sandbox-side reader could
  use anonymous REST GETs for public repositories and assemble PR conversation
  comments, reviews and inline replies. Alternatively, the daemon could
  accept a view request in the style of #69. In that design, how would it
  support public dependency URLs while limiting private reads to repositories
  the sandbox is authorized to see?
- Settle how host edits interact with the agent and `mbox pr select` in
  Step 7. How does the agent see the user's edits, and what happens if it
  subsequently updates the proposal's title or body? How should the selector
  expose editing and resume after the editor exits?
- Follow-ons include `pr review --since-last`, distributing `tuicr` in a
  container, and a warning when deleting a sandbox with unfiled proposals.
  A sandbox archive needs its proposal records, feedback and a self-contained
  Git bundle rooted at its version refs. Copying a shared store would include
  other sandboxes' unpublished work. Sandbox archives and posting GitHub
  comments or issues have separate epics. [Archiving #37](https://github.com/multibox-sh/multibox/issues/37) · [Comments and issues #69](https://github.com/multibox-sh/multibox/issues/69)

## Architectural changes

The sandbox client submits and reads proposals over the authenticated daemon
connection. The daemon imports Git objects, queues versions, reads their
feedback with `tuicr` and cleans up proposals whose OpenShell sandbox ID has
gone away. The host CLI reads and updates the same records directly. It runs
the interactive review, editor, Git push and GitHub filing in the user's
process.

The sandbox registration supplies the repository's multibox configuration
name. Fetching, listing the push destination and filing use that name's
**current** upstream and fork settings. Changing the fork can fix a filing
problem for queued work. If the upstream moves, the user can update
`origin` in an existing sandbox with `git remote set-url`. If the repository
configuration is deleted, commands that need it report the missing name.
Repo deletion can warn about affected sandboxes and proposals.

### Host data

Under `$XDG_DATA_HOME/multibox/`, keep unpublished objects and review data
in owner-only directories.

| Path | Owner and contents |
| --- | --- |
| `repos/<repo>/.git/` | Shared object store for the named multibox repository. Keep the work tree on a host-created `mbox` branch with an empty commit. Review reads an explicit range without checking out sandbox files. |
| `refs/heads/pr/<sandbox>/<branch>/<n>` in that store | A create-only branch retains version `n`'s head and its ancestors, including the review base. |
| `prs/<encoded-branch>.<sandbox>/pr.json` | Proposal, versions numbered from 1, review bookkeeping and filing result. The daemon and host CLI share one short-held `.lock` beside this file. |
| `tuicr/` | One multibox-private session store. On Linux set `XDG_DATA_HOME` to the multibox data directory for `tuicr`. On macOS give it one private `HOME` at `.tuicr-home/`, with `Library/Application Support/tuicr` linked to the same `tuicr/` directory. |

Use `<branch>.<sandbox>` in the host CLI, splitting at the last dot. Require
proposed branch names to use lowercase ASCII letters, digits, dot, underscore,
hyphen and slash, satisfy Git's branch-name rules, and start and end with a
character other than dot. In the proposal directory name replace every slash
with `%2f`. Percent is outside the alphabet, so the encoding is reversible.
Check that the complete encoded component fits the filesystem. For example,
`feat/api.v2` in `my-sandbox` gets directory `prs/feat%2fapi.v2.my-sandbox/`
and first branch `pr/my-sandbox/feat/api.v2/1`.

Each proposal records its repository name, branch, sandbox name and OpenShell
ID. A version consists of the title, body, draft flag, branch head OID, review
base OID and intended base target. The target names either a branch upstream
or another proposal in the same sandbox. The two OIDs give local review a
stable diff. The target tells filing where to open the PR. The record also
holds per-version edits, rejection or filing status, and the review session
slug and whether it had comments on exit. After filing, it holds the GitHub
PR number and URL, published head repository and branch, and last filed
version and pushed OID.

### Writers and lifetime

Use the proposal lock for local read-modify-write operations. Read the record
under the lock, check the owner ID, and commit with `paths::write_json`.
Git serializes ref creation. Release the lock for fetches, human input,
`tuicr`, pushes and GitHub calls. After any of those, reopen the existing
record and apply the result to the selected version if it still belongs to
the same sandbox. An agent can queue the next version while review is open.

A stopped sandbox retains its proposals. Daemon reconciliation removes a
deleted sandbox's proposal directories and their recorded version branches,
even if it had no VMs. Only the matching owner ID can see or change a proposal
from a sandbox. If stale state occupies a reused name, report the collision
and allow a different branch name. Keep other proposals' Git refs. Remove a
review session best-effort with `tuicr review rm --repo <checkout> --session
<slug>` once no surviving version uses that checkout and slug. An active
review can leave a session for later cleanup. Filed PRs stay on GitHub.

## Plan of work

### Step 1 - Queue versioned proposals

Add the sandbox create, update and list commands and host list. Send the Git
bundle as base64 in the existing JSON request. Raise the line limit to 1 MiB
and bump the protocol version. Check the whole encoded line, including the
newline, before sending and on receipt. Base64 leaves at most 768 KiB for
the bundle before accounting for the proposal text and JSON envelope.

Verify the bundle against the shared Git store, fetching upstream objects
as needed. Require one advertised ref matching the proposed branch, valid
and connected objects, and a base commit that is an ancestor of the head.
Knowledge of a full commit OID permits its use as a base within this store,
including an unpublished commit. Resolve a parent proposal within the
authenticated sandbox. Queueing records the target independently of its
current tip. A moved or deleted upstream branch, or a parent with a
different filed tip, can still have a valid local review range. For
concurrent imports use the verified head OID or a request-specific ref
throughout. Disable Git hooks, tag following and recursive submodule
fetches during import.

On create, claim the directory exclusively and create the proposal, then
use the same operation as update to append version 1. Under its lock, check
the expected previous version, create the numbered Git branch with an
expected absent value and append the version to `pr.json`. On error, remove
the ref this call created. If the first version fails, also remove the new
proposal. Preserve earlier versions on update failure. If Git reports a ref
name collision, include the conflicting name in the error. For example, once
`pr/my-sandbox/feat/1` exists, Git cannot create `pr/my-sandbox/feat/1/1`
for a proposal named `feat/1`.

Exercise two sandboxes sharing a repository, queuing from a known base
after its target moves, a failed first version, concurrent updates and name
reuse with stale data. Update [architecture.md](../architecture.md) as the
storage and process changes land.

### Step 2 - Review locally and return comments

Show the selected version's title and body and review its commits with
`tuicr -r <base-oid>..<head-oid>` in `repos/<repo>/`. Disable hooks,
external diff drivers and text converters. Use the same private environment
for all `tuicr` commands. This reviews a child's layer even if the eventual
GitHub PR from a fork will include its parents.

Read both documented stderr markers while leaving the TUI on the terminal.
`tuicr-session:` identifies the session at startup. Save its slug for the
selected version so comments can also be read during review. On successful
exit, use the **total** comment count in `tuicr-summary:`, including comments
from earlier runs, to record whether the session has any comments. File
review marks are for the user's convenience. The user signals completion
by filing the proposal or asking the agent to go over the comments.

For `mbox pr read-comments`, resolve the session through the requesting
sandbox's proposal and return the version reviewed. If the session's latest
run exited with zero comments, return an empty list. `tuicr` can print a
slug at startup and discard the empty session on exit. During review or
after an exit with comments, read the current comments with
`tuicr review comments --repo <checkout> --session <slug>` and surface
read errors. Editing only the title or body preserves the earlier version's
review.
Only a host review associates a session with a proposal. Two proposals
reviewed at the same range in one checkout can share its comments.

Implement rejection for the selected version. Exercise reopening a review
with existing comments, a text-only update, a changed range, zero comments
with and without review marks, and cleanup of a shared or active session.
Bound list and feedback replies to the protocol limit. Check the private
data path on both Linux and macOS.

### Step 3 - File approved versions on GitHub

Resolve the current upstream and push destination. For an upstream target,
fetch its live branch. For a proposal target, look up its filed PR and
current head. Report an unfiled parent or missing target before pushing.
For direct stacks use the parent's upstream head as the GitHub base. For
fork stacks check the filed parent and follow the chain to its upstream
branch for the GitHub comparison. Report a cycle if a target repeats.

Compare the selected head against that live base and check whether the
changes would merge cleanly. An upstream fast-forward can leave the proposed
diff intact. A rewritten base or a different filed parent can change it.
Show the actual GitHub comparison and any conflict in the approval preview,
along with the destination, title, body, draft flag and shortlog. The check
is advisory and describes the target at the time it was fetched. The daemon
can expose the same target information in `mbox pr list` when available.

After **File**, push the selected head to the host-chosen branch and
destination in the preview, then create or update the PR with the user's
`gh` login. Use an explicit Git lease expecting an absent head on first push
or the recorded pushed OID on update. Once a PR exists, its URL and head
identify the PR to update. Explain if a changed fork setting points somewhere
other than that PR's head repository.
Under the proposal lock, re-read the record. If another filer filled in a
previously empty PR URL, report the race and the remote result for the user
to inspect. Keep the first recorded result and leave any duplicate on GitHub.
Otherwise record the URL, published head, version and OID together.

Exercise changing the fork after queueing, an upstream that advances or
disappears, a parent filed at a different tip, a concurrent first filing,
and an agent update during the prompt. Verify direct and fork filing,
including updating the same child PR after its parent is squash-merged.
Durable filing intent and automated recovery after a lost remote response
are possible follow-ups.

### Step 4 - Switch sandbox GitHub access to read-only

Make the repository provider optional and replace the read/write profile with
a read-only one. Ensure newly created sandboxes can only attach a read-only
repository provider, including on hosts with an old provider. Update Git
policy, clone setup, agent instructions and Getting Started together. Check
an anonymous public clone and fetch and a private clone with a read-only
token. Exercise the chosen reader from a tokenless sandbox against a public
dependency's issue and PR, including an inline review reply. Document its
invocation and verify the sandbox policy excludes pushes and API writes.

### Step 5 - Select proposals interactively

Build the host selector on the same list, review, file and reject operations.
Show dependencies and queued updates, refresh when proposals change, and keep
the selected version identifiable when returning from review.

### Step 6 - Open the selector in Kitty

Connect the selector to the sandbox window lifecycle. Exercise the first
proposal arriving in an open window, reattaching to a sandbox with queued
work and repeated updates in a window that already has a selector. Update
the terminal guide and add command reference entries alongside each CLI change.

### Step 7 - Preview and edit the proposal text before filing

Add **Edit** to the filing prompt. Store any host text override against the
selected version and show the revised preview before approval. Cancel exits
without publishing.

Share the editing flow with the host's `mbox pr edit` command. Open a
Markdown file with the proposal's title in YAML frontmatter and its body below.
Resolve the editor on the host with `git var GIT_EDITOR`, which follows
Git's editor selection rules, including `git config core.editor`. Check that
a multiline body and a title containing YAML punctuation survive an edit and
appear as previewed when filed. This step can land last because users can
edit a filed PR on GitHub in the meantime.
