# Security Policy

## What we consider a vulnerability

Potential vulnerabilities will be evaluated on a case-by-case basis to determine their impact
on users. Particular attention will be paid to vulnerabilities that allow code running in a
sandbox to execute code in the host or bypass OpenShell egress rules.

An exclusion:

- The security of the a MultiBox sandbox is considered as a whole; while OpenShell policies allow
  restricting egress to particular binaries running within the Sandbox, we do not consider one
  binary being able to use another binary's egress permissions a vulnerability.

## Reporting a Vulnerability

Report a vulnerability using **[this form](https://github.com/multibox-sh/multibox/security/advisories/new)**.
For more information, see the
[GitHub documentation](https://docs.github.com/en/code-security/how-tos/report-and-fix-vulnerabilities/report-privately)
for private vulnerabvility reporting.

Vulnerabilities in dependencies should be reported according to the security policy of those projects.

## Response timeline

MultiBox is a side project, largely maintained in spare time, but we will attempt to handle
vulnerabilities in a timely fashion. If you do not receive a response within a week, you can
mail [Owen Taylor](mailto:otaylor@fishsoup.net).
