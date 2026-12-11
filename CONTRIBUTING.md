# Contributing to MultiBox

## Use of AI

It is expected that contributors will be using AI to create their contributions
to MultiBox, and such contributions are welcomed. Some notes on doing so
responsibly:

- The valuable part of any bug report or feature request is the part that does
  not come from AI: what were you (the human) doing, or what did you want to
  do. Concentrate the communication around that.
- As a contributor, you are expected to stand by issues, pull requests, and
  comments that you post. If you are unable to understand some part sufficiently
  to verify a statement, then mark that part and identify the model:

  "I'm not sure about the accuracy of this, but according to Claude Opus 5.5,
  the bug is occurring because: ..."

  Identifying the model helps the maintainers judge how much weight to give
  statements that you can't evaluate yourself.

- You do not need to understand and check every line of code in a pull request;
  however you should have a high-level understanding:
  - what is being changed?
  - why is it being changed?
  - is the amount of code proportionate to the feature?
  - if restructuring of existing code was needed to add a feature, is it in
    separate commits?
  - have you run it and checked that it does what it claims?

## Using MultiBox to develop MultiBox

You can use MultiBox to develop itself. Setting it up looks like:

```sh
# Import a Fedora Cloud image, for the dev VM
mbox vmimage import --take fedora-45 ~/Downloads/Fedora-Cloud-Base-Generic-45-1.4.aarch64.qcow2
# This is the master download server - use a mirror local to your country
mbox config set fedora.mirror https://dl.fedoraproject.org/pub/fedora/linux
# Add the repository; use your fork's URL if you can't push to multibox-sh/multibox
mbox repo add multibox https://github.com/multibox-sh/multibox --prefix=mb \
    --feature tool:rust --feature tool:rsync --feature tool:shellcheck --feature docs:agents \
    --feature vm-egress:fedora-mirror --feature vm-egress:fedora-registry \
    --feature vm-egress:crates.io --feature vm-egress:openshell
# Give its sandboxes enough VM memory for the dev VM
mbox config set repos.multibox.sandbox_vms.max_memory_mib 16384
# Then create a sandbox to develop your feature
mbox sandbox create -r multibox -a <agent> my-cool-feature
```

The agent builds and unit-tests MultiBox in the sandbox, and tests everything
else in a _dev VM_: a Fedora VM, created by the sandbox, where a second MultiBox
runs. For that:

- The Fedora image must be the same release as the sandbox (the latest stable
  Fedora), for your host's architecture.
- The host must support nested virtualization: on a Mac, an M3 or later and
  macOS 15 or later; on Linux, KVM's nesting enabled.

Some classes of feature (like anything specific to macOS) can't be tested
inside MultiBox. See
[developing-in-a-sandbox.md](docs/development/developing-in-a-sandbox.md) for
the details.

## Issues and Pull Requests

An obvious bugfix or simple feature addition can start off with a pull request. Make sure
that the pull request description clearly identifies what is being fixed and why.
An example of a simple feature addition would be adding a new repository feature that
doesn't require any changes to the rest of the MultiBox code.

Anything else should start with an issue. Try to keep issues as short and readable
as possible, while providing sufficient detail:

For bug reports:

- What were you doing
- What went wrong
- Details of your environment
- If possible: a recipe to reproduce the bug

Any sort of diagnosis or suggested fix is optional. If provided, see the note about
marking unverified model statements above.

For feature requests:

- What are you trying to accomplish
- How do you imagine the feature working from a user/agent perspective

Do not provide a detailed implementation plan. Possible implementation details can be sketched
out briefly if they clarify how the feature would work or why it is possible.

## Implementing approved features

Any issue with the "greenlit" label is fair game for implementation.
If the issue doesn't have sufficient detail to start implementation,
then you should propose a plan first and settle open questions with the maintainers.

This can be done in a comment thread for simple issues - just add a comment
proposing what you want to do, but larger issues (issue type "Epic") need
a more complete implementation plan.

This is done as follows - create a draft PR that adds an implementation plan
as `docs/development/epics/<topic>.md`. There is a `SAMPLE.md` in that
directory that shows the appropriate structure. Maintainers will review the plan
in detail, comment on it, and eventually approve it.

Implementation PRs should reference the plan PR. Once implementation is complete
and landed, the plan PR should be _closed without merging_.

More information about creating PRs can be found in [AGENTS.md](AGENTS.md),
particularly its [Conventions](AGENTS.md#conventions) section.

## Working prototypes

OK, so say you have a feature that you need to get your work done, or an idea that
was burning a hole in your head, and you just went ahead and implemented
it and it's a lot of code, but it works and it's cool. What then?

File an issue as described above, and then go ahead and file a draft pull request
that references it. Understand such pull requests will be treated as prototypes,
and the maintainers might want a different design, a different implementation,
or reject the feature entirely.

## Reporting security vulnerabilities

See [SECURITY.md](SECURITY.md).

## Licensing

By contributing to this project, you are licensing your contributions under the
project license (Apache License 2.0) and certifying that you have the right to do so.
No explicit DCO or Signed-off-by: is required.
