Severity:

- `critical`: data loss or corruption, a reachable security vulnerability, a broken build, or a core workflow that fails or produces materially wrong results.
- `high`: a serious failure with narrower impact, such as a broken integration or work silently dropped on retry.
- `medium`: any other concrete bug or regression, including on a less common path. Severe inefficiency on realistic input also qualifies, even when the result is correct.

Omit purely advisory findings about code quality, style, maintainability or coverage without user-facing impact.
