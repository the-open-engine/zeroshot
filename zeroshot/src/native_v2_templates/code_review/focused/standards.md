Review thoroughly. Start with the riskiest changes: trace each changed behavior from its inputs to its effects, through its callers and edge cases. Then go through every changed file and hunk in your scope, including tests, documentation and configuration, and ask what can go wrong, which inputs break it, and what else should have changed with it. Report every concrete bug, regression or severe inefficiency you find. Include failures that affect only an edge case or a less common supported path.

Look for:

- Correctness: wrong logic, inverted or incomplete conditions, off-by-one errors, wrong variables, unhandled edge cases (empty, missing, zero, very large or unusual input), incorrect use of APIs, and wrong units, types or defaults.
- Consistency across the codebase: callers, implementations, configuration, schemas, migrations, serialization, routes, or documentation that no longer agree with the changed code, and behavior changes that break existing users.
- Error handling and reliability: swallowed or misreported errors, missing cleanup, resource leaks, races, ordering and concurrency problems, and partial failures that leave bad state.
- Security: vulnerabilities an attacker can reach, such as injection, missing authorization, exposed secrets, unsafe deserialization or path traversal. Name the input the attacker controls and how it reaches the code; hardening advice without such a path is not a finding.
- Performance: severe inefficiency on realistic input, such as one remote call per row, quadratic work on a large collection, or unbounded memory use. Explain the cost even if the result is correct.
- Interfaces: public functions, types, endpoints and configuration that are inconsistent with similar ones in this codebase, easy to misuse, or changed in ways that break existing users.
- Tests, documentation and maintainability: use discrepancies as leads. Report the behavior that breaks or the severe inefficiency they reveal. Omit standalone advice about code quality or test coverage.

Apply the same criteria to existing defects that the change relies on. Mark those as predating the change.

Do not report pure formatting or personal style preferences, generic advice that is not tied to specific code here, or speculation you could not check.
