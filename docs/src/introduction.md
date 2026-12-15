# Introduction

MultiBox is a collection of tools for managing environments ("boxes") for local development.

- _Sandboxes_ provide isolated environments where agents can develop new code safely isolated.
- _Virtual Machines_ extend the capabilities of sandboxes to allow agents and humans to work with full operating systems
- _Toolboxes_ (planned) allow rapid access to tools and operating systems

These capabilities are flexible - MultiBox can run on different operating systems,
work with different coding agents, and target many different types of development.
But flexibility is not the primary goal of MultiBox, the primary goals are convenience and robustness.

Some examples:

- The user defines repositories once, then can spin up a task-specific sandbox for a repository in seconds.
- A system of composible _features_ allows easy creation of an appropriate development environment for each repository.
- Terminal integration and global hotkeys allow the user to quickly and seamlessly hop between different tasks
- MultiBox inherits the powerful sandboxing system of OpenShell. When a VM is attached to a sandbox,
  network traffic leaving the VM is routed through the sandbox, so the OpenShell policy controls it too.

## Philosophy

AI coding agents have gotten to the point of being as good or better than humans at coding and debugging tasks.
One response to this is that humans should turn programming over to AI,
and retreat to be being product managers and testers. Changes no longer have human authorship.

The philosophy of MultiBox is that this is wrong - that human authorship has real value and should be preserved,
and that collaboration between human and AI should be an ongoing process during the development of changes.
This is especially important for Open Source development. An agent will do the best job it can based on the
task at hand, but cannot be _responsible_ for a change - that is up to a human.

That collaboration can be largely achieved by simply running a coding agent unrestricted on your computer,
but that is not a responsible route to take in 2026. Supply chain attacks and prompt injections put credentials
and private data at risk. The goal of MultiBox is to make developing in a sandbox as fast, convenient and
powerful as local development.

In fact, we can even be _better_ - development can be more reproducible and better organized by standardizing
the development environment and workflow.

What does fall by the wayside is human coding. IDE integration is an explicit non-goal for MultiBox.
At a professional level, having a human typing in code is not a defensible practice at this point,
except for some specialized areas.

## Workflow

1. Human (with agent assistance) develops the specification of a feature
2. Human creates a sandbox with a coding agent (`mbox sandbox create`)
3. Agent commits the change and queues a **pull request proposal** for review
4. Human tests the change in the sandbox, reviews the proposal on the host and gives the agent feedback
5. Human files the approved proposal, opening a pull request on GitHub
6. A different human reviews the pull request and merges it (or requests changes)

## License

MultiBox is copyright by the MultiBox project authors, and licensed under the
[Apache License 2.0](https://www.apache.org/licenses/LICENSE-2.0).
