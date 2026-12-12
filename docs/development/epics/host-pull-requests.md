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
- On the host, `mbox pr file` shows the selected version's title, body and
  commit shortlog and prompts for **File**, **Edit** or **Cancel**. Choosing
  File approves publication, even if the user skipped `tuicr`. Edit opens
  the PR text in the user's editor and returns to the prompt with the revised
  text. The same editor is available separately through `mbox pr edit`.
  The base, commits, PR text and draft status being filed belong to the
  selected version. An agent update arriving during review or filing cannot
  silently replace it. Filing an update publishes it to the existing PR.
- `mbox pr select` provides an interactive list with review, file and reject
  actions. A sandbox's Kitty window opens a host pane running the selector
  when proposals appear. The same commands are usable from an ordinary
  terminal.
- Public repositories can be cloned and fetched anonymously. An optional
  read-only token supports private repositories.
- Queued versions and review comments survive a stopped sandbox and are
  removed when it is deleted. Filed PRs stay on GitHub.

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
- `tuicr` 0.30.0 accepts a revision range and exposes local comments through
  `tuicr review comments --session`.

## Open questions and decisions

- Settle the repository setup CLI when designing the filing step. `mbox repo
  add --fork` is the proposed spelling. In fork mode, decide how to select an
  existing fork or offer to create one. Settle the spelling for selecting a
  proposal's base with the sandbox commands.
- Consider allowing a PR body to refer to another proposal in the same stack
  before its GitHub number is known. For example, the agent could queue B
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
  subsequently updates the PR text? How should the selector expose editing
  and resume after the editor exits?
- Follow-ons include `pr review --since-last`, distributing `tuicr` in a
  container, and a warning when deleting a sandbox with unfiled proposals.
  Sandbox archives should include the queue and its Git objects. Archiving
  belongs to [#37](https://github.com/multibox-sh/multibox/issues/37). Posting
  GitHub comments and filing issues belong to [#69](https://github.com/multibox-sh/multibox/issues/69).

## Plan of work

### Step 1 - Queue versioned proposals

Add the sandbox create, update and list commands and the host list command.
Send the Git bundle as base64 in the existing JSON request. Raise the JSON
line limit to 1 MiB and bump the protocol version. Base64 leaves at most
768 KiB for the bundle before accounting for the PR text and JSON envelope.
Check the complete encoded line, including its newline, before sending it so
the client can report an oversized proposal. Enforce the limit on receipt.
Resolve the repository from the sandbox registration and fetch its upstream
objects into a host bare repository.
Verify bundle prerequisites, the single proposed tip, object integrity and
ancestry against the recorded base. Keep private refs for queued versions,
including a child's parent revision. Preserve the objects needed for pending
reviews across daemon restarts. Exercise two independent branches, a chain,
an interrupted update, and deletion followed by reuse of the sandbox name.

### Step 2 - Review locally and return comments

Implement host review and reject, and sandbox read-comments. Show the PR text
and the diff from the proposal's recorded parent or upstream base to its tip,
so reviewing a child shows just its layer. Identify the GitHub base when it
differs from the local review base. Associate the review session and its
comments with that version. Verify that host-side review can display
repository content without running repository-provided programs and that
feedback is still identifiable after the agent queues a revision.

### Step 3 - File approved versions on GitHub

Add direct and fork destinations to repository setup. Use host Git and the
user's existing `gh` login to push the selected tip to a host-chosen branch
and create or update the ordinary PR. Record its repository, number and URL.
Check the lower PRs before pushing a child. Surface a changed parent that
affects the diff the user is filing. Handle retries after a successful push
or PR creation, and detect unexpected remote branch changes before replacing
a previously filed tip. Exercise both push destinations, including rebasing
B after A is squash-merged upstream and filing B's update to the same PR.
Check that an agent can discover fork mode before queuing A, and that an
update queued during filing cannot replace the approved version.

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

### Step 7 - Preview and edit the PR text before filing

Add the File, Edit and Cancel prompt to `mbox pr file`. Show the title, full
body, GitHub base branch and shortlog for the commits the PR will include
before any push or GitHub update. After an edit, show the revised preview.
Cancel exits without publishing.

Share the editing flow with the host's `mbox pr edit` command. Open a
Markdown file with the title in YAML frontmatter and the PR body below it.
Resolve the editor on the host with `git var GIT_EDITOR`, which follows
Git's editor selection rules, including `git config core.editor`. Check that
a multiline body and a title containing YAML punctuation survive an edit and
appear as previewed when filed. This step can land last because users can
edit a filed PR on GitHub in the meantime.
