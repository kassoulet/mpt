# Security policy

openmodplug parses module files that often come from untrusted sources. A
file that makes the parser or player panic, hang, or allocate far more
memory than its size justifies is a security bug.

## Reporting

Please report vulnerabilities privately through GitHub's
[security advisory form](https://github.com/kassoulet/openmodplug/security/advisories/new)
rather than in a public issue. Include the module file, or a way to build
it, and the crate versions. You should get an answer within a week.

## Supported versions

Only the latest released version receives fixes while the project is at
0.x.
