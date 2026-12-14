This is a template for a plan for implementing a large feature or change.
See [CONTRIBUTING.md](../../../CONTRIBUTING.md) for more information.

1. Copy this document as `<topic>.md`, and delete everything above `---`.
2. Research and draft a plan.
3. File a draft PR in https://github.com/multibox-sh/multibox
   that adds the plan.
4. Revise the document based on feedback, and update the PR.
5. Once the PR is approved by the maintainers, and all open questions
   are either resolved or deferred, work can proceed on the
   implementation. Implementation PRs should reference the plan PR.
6. During work, push updates to the plan PR to link to implementation PRs
   and to indicate deviations from the original plan. Don't worry about
   marking which PRs have merged.
7. After work is complete, the plan PR is closed rather than merged.

---

# {Title of epic}

Issue: #{NNN}

High-level description of what is being changed and why.

## Scope

Details of what things should look like at the end.

## Research findings

What was investigated while preparing the plan that
is relevant to decisions, or needed for implementation.
Keep it short.

## Open questions and decisions

- Q1. An open question? More details.
- Q2. **Resolved decision**. More explanation.
- Q3. Another open question. **Deferred until Step 1 is complete**.

## Architectural changes

How the epic changes what [architecture.md](../architecture.md) describes:
new or changed components, files and directories, threads, processes or
locking. Keep it at that document's level of detail. Leave this section out
if nothing there changes.

## Plan of work

[Steps should roughly correspond to independent pull requests.]

### Step 1 - {title of step 1}

_Filed as PR #{NNN}_

Description of the first step.

**Update**: a significant difference from the original plan.

### Step 2 - {title of step 2}

Description of the second step.
